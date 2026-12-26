use crate::interrupted;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use clap::Subcommand;
use gitvane_core::ci_finished::{CiFinished, ci_finished};
use gitvane_core::guarded_pull_request::{REPOSITORY_MISMATCH, guarded_provider_write};
use gitvane_core::provider_commands::{
    ProviderCommandSource, get_provider_job_log_impl, get_provider_review_files_impl,
    get_provider_review_impl, load_provider_review_events_impl, load_provider_review_page_impl,
    submit_provider_review_impl,
};
use gitvane_core::review_comparison::{missing_from_provider, prepare_review_comparison};
use providers::contract::dto::visible_text;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use shared_errors::{Error, ErrorClass};
use shared_types::WorkspaceReview;
use shared_types::provider::{
    ProviderChangedFile, ProviderJobLogRequest, ProviderPullRequestTimeline, ProviderRepository,
    ProviderReviewDetail, ProviderReviewPage, ProviderReviewSection, ProviderReviewSubmit,
};

use crate::GlobalArgs;
use crate::commands::pr::{linked_account, provider_service};
use crate::commands::review::AgentRuns;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::{Local, Target};
use crate::views;
use workspace_runtime::agent_author::PullRequestRef;
use workspace_runtime::jobs::MutationInterruption;
use workspace_runtime::repository_scope::RepositoryScope;
use workspace_runtime::review_inventory::local_review_files;

use super::review::parse_payload;
use super::review_provider_comment::{self, CommentWriteCommand};

const CURRENT_DIRECTORY: &str = ".";
const INVALID_REPOSITORY: &str = "provider review repository is invalid";
const INVALID_SUBMISSION: &str = "provider review submission is invalid";
const INVALID_JOB_LOG: &str = "provider review job log request is invalid";
const SUBMISSION_CONFIRMATION_INVALID: &str = "provider review confirmation token is invalid";
const SUBMISSION_CONFIRMATION_MISMATCH: &str =
    "provider review confirmation token names another submission";
const SUBMISSION_HEAD_CHANGED: &str = "provider review head changed before submission";
const SUBMISSION_ACTION_UNAVAILABLE: &str = "provider review action is unavailable";
const SUBMIT_COMMAND: &str = "review.provider.submit";
const FILES_COMMAND: &str = "review.provider.files";
const FILES_ABOUT: &str = "List every changed file of a provider review, completing the list \
     from the linked repository when the provider leaves files out";
const FILES_BASE_UNKNOWN: &str = "the provider names no base commit for this review";
const LOCAL_FILE_MARK: &str = "local comparison";
const FILES_PATH_UNREADABLE: &str = "the repository path is not UTF-8";
const FILES_LEFT_OUT: &str = "not every changed file is listed";
const NO_COLOR_ENV: &str = "NO_COLOR";
const SGR_RESET: &str = "\u{1b}[0m";
const SUBMISSION_CONFIRMATION_VERSION: u32 = 1;
const SUBMISSION_CONFIRMATION_MAX_BYTES: usize = 262_144;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProviderTimelineReport {
    timeline: ProviderPullRequestTimeline,
    ci_finished: Option<CiFinished>,
    ci_error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProviderFilesReport {
    files: Vec<ProviderChangedFile>,
    local_files: Vec<ProviderChangedFile>,
    local_error: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct SubmissionConfirmation<T> {
    version: u32,
    request: T,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProviderWritePreview<T> {
    pub(crate) request: T,
    pub(crate) confirmation_token: String,
}

pub(super) fn numbered_write_preview<T: Serialize + Clone>(
    command: &'static str,
    request: T,
    number: u64,
    title: &str,
) -> Result<Output, Failure> {
    let token = confirmation_token(&request)?;
    let text = format!("#{number}\t{}\nconfirm\t{token}\n", views::sanitize(title));
    Output::new(command, &ProviderWritePreview { request, confirmation_token: token }, text)
}

pub(crate) fn confirmation_token<T: Serialize + Clone>(request: &T) -> Result<String, Error> {
    let bytes = serde_json::to_vec(&SubmissionConfirmation {
        version: SUBMISSION_CONFIRMATION_VERSION,
        request: request.clone(),
    })
    .map_err(|_| Error::Validation { reason: SUBMISSION_CONFIRMATION_INVALID.to_owned() })?;
    let token = URL_SAFE_NO_PAD.encode(bytes);
    if token.len() > SUBMISSION_CONFIRMATION_MAX_BYTES {
        return Err(Error::Validation { reason: SUBMISSION_CONFIRMATION_INVALID.to_owned() });
    }
    Ok(token)
}

pub(crate) fn require_confirmation<T: Serialize + Clone + DeserializeOwned>(
    token: &str,
    request: &T,
) -> Result<(), Error> {
    if token.len() > SUBMISSION_CONFIRMATION_MAX_BYTES {
        return Err(Error::Validation { reason: SUBMISSION_CONFIRMATION_INVALID.to_owned() });
    }
    let bytes = URL_SAFE_NO_PAD
        .decode(token)
        .map_err(|_| Error::Validation { reason: SUBMISSION_CONFIRMATION_INVALID.to_owned() })?;
    let confirmation: SubmissionConfirmation<T> = serde_json::from_slice(&bytes)
        .map_err(|_| Error::Validation { reason: SUBMISSION_CONFIRMATION_INVALID.to_owned() })?;
    if confirmation.version != SUBMISSION_CONFIRMATION_VERSION {
        return Err(Error::Validation { reason: SUBMISSION_CONFIRMATION_INVALID.to_owned() });
    }
    if confirmation_token(&confirmation.request)? != confirmation_token(request)? {
        return Err(Error::Validation { reason: SUBMISSION_CONFIRMATION_MISMATCH.to_owned() });
    }
    Ok(())
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ProviderReviewCommand {
    #[command(about = "Show a provider pull request review")]
    Show {
        #[arg(long, value_parser = crate::parse_text, help = "Provider repository to inspect")]
        repository: String,
        #[arg(long, help = "Pull request or issue number")]
        number: u64,
    },
    #[command(about = "Show a provider pull request timeline")]
    Timeline {
        #[arg(long, value_parser = crate::parse_text, help = "Provider repository to inspect")]
        repository: String,
        #[arg(long, help = "Pull request or issue number")]
        number: u64,
    },
    #[command(about = "Read one page of a provider review")]
    Page {
        #[arg(long, value_parser = crate::parse_text, help = "Provider repository to inspect")]
        repository: String,
        #[arg(long, help = "Pull request or issue number")]
        number: u64,
        #[arg(long, value_parser = crate::parse_text, help = "Commit expected at the review head")]
        expected_head: String,
        #[arg(long, value_enum, help = "Review section to read")]
        section: ReviewSectionArg,
        #[arg(long, value_parser = crate::parse_text, help = "Continuation cursor from the previous page")]
        cursor: String,
    },
    #[command(about = FILES_ABOUT)]
    Files {
        #[arg(long, value_parser = crate::parse_text, help = "Provider repository to inspect")]
        repository: String,
        #[arg(long, help = "Pull request or issue number")]
        number: u64,
    },
    #[command(about = "Submit a provider review")]
    Submit {
        #[arg(long, value_parser = crate::parse_text, help = "JSON payload for this operation")]
        payload: String,
        #[arg(long, value_parser = crate::parse_text, help = "Confirmation token from the preview")]
        confirm: Option<String>,
    },
    #[command(flatten)]
    Comment(CommentWriteCommand),
    #[command(about = "Read a provider review job log")]
    JobLog {
        #[arg(long, value_parser = crate::parse_text, help = "JSON payload for this operation")]
        payload: String,
    },
}

crate::value_enum! { pub enum ReviewSectionArg => ProviderReviewSection { Files, Comments, Checks, Statuses, } }

impl ProviderReviewCommand {
    pub fn detached(&self) -> bool {
        matches!(
            self,
            Self::Show { .. } | Self::Timeline { .. } | Self::Page { .. } | Self::JobLog { .. }
        )
    }
}

fn require_repository(
    requested: &ProviderRepository,
    linked: &gitvane_core::cli_provider::LinkedAccount,
    cached: &store::ProviderRepositoryRecord,
) -> Result<(), Error> {
    if requested.connection_id != linked.profile.account.connection_id
        || requested.remote_id != cached.remote_repository_id
        || !requested.full_path.eq_ignore_ascii_case(&cached.full_path)
    {
        return Err(Error::Validation { reason: REPOSITORY_MISMATCH.to_owned() });
    }
    Ok(())
}

pub(crate) async fn require_current_head(
    service: &gitvane_core::provider_service::ProviderService,
    repository: &ProviderRepository,
    number: u64,
    expected_head: &str,
) -> Result<ProviderReviewDetail, Error> {
    let detail = get_provider_review_impl(service, repository.clone(), number).await?;
    if detail.request.head_oid != expected_head {
        return Err(Error::Validation { reason: SUBMISSION_HEAD_CHANGED.to_owned() });
    }
    Ok(detail)
}

async fn require_current_submission(
    service: &gitvane_core::provider_service::ProviderService,
    request: &ProviderReviewSubmit,
) -> Result<ProviderReviewDetail, Error> {
    let detail =
        require_current_head(service, &request.repository, request.number, &request.expected_head)
            .await?;
    if !detail.actions.contains(&request.action) {
        return Err(Error::Validation { reason: SUBMISSION_ACTION_UNAVAILABLE.to_owned() });
    }
    Ok(detail)
}

pub(super) fn confirmed_receipt_output<T: Serialize>(
    command: &'static str,
    receipt: &T,
    confirmed: bool,
    detail: &str,
) -> Result<Output, Failure> {
    let output = Output::new(command, receipt, format!("{}\n", views::sanitize(detail)))?;
    if confirmed { Ok(output) } else { Ok(output.with_exit_class(ErrorClass::Conflict)) }
}

pub(super) fn submission_output(
    command: &'static str,
    receipt: shared_types::provider::ProviderReviewReceipt,
) -> Result<Output, Failure> {
    confirmed_receipt_output(command, &receipt, receipt.confirmed, &receipt.detail)
}

pub(crate) async fn confirmed_provider_write<T, Fut>(
    sql: Arc<store::SqlStore>,
    local: &Local,
    expected_link: store::RepositoryProviderLinkRecord,
    cached: store::ProviderRepositoryRecord,
    write: impl FnOnce() -> Fut + Send + 'static,
) -> Result<T, Failure>
where
    T: Serialize + Clone + Send + 'static,
    Fut: std::future::Future<Output = Result<T, Error>>,
{
    interrupted::reaching(interrupted::PROVIDER);
    guarded_provider_write(sql, expected_link, cached, write, |operation| {
        local.stack_mutation(MutationInterruption::Unsupported, operation)
    })
    .await
}

pub async fn submit_confirmed<S: ProviderCommandSource + 'static>(
    source: Arc<S>,
    sql: Arc<store::SqlStore>,
    local: &Local,
    expected_link: store::RepositoryProviderLinkRecord,
    cached: store::ProviderRepositoryRecord,
    request: ProviderReviewSubmit,
) -> Result<Output, Failure> {
    let receipt = confirmed_provider_write(sql, local, expected_link, cached, move || async move {
        submit_provider_review_impl(source.as_ref(), request).await
    })
    .await?;
    submission_output(SUBMIT_COMMAND, receipt)
}

pub(crate) async fn linked_write_link(
    sql: &Arc<store::SqlStore>,
    local: &Local,
    linked: &gitvane_core::cli_provider::LinkedAccount,
    cached: &store::ProviderRepositoryRecord,
    requested: &ProviderRepository,
) -> Result<store::RepositoryProviderLinkRecord, Failure> {
    require_repository(requested, linked, cached)?;
    linked_repository_link(sql, local, cached).await
}

pub(crate) async fn linked_repository_link(
    sql: &Arc<store::SqlStore>,
    local: &Local,
    cached: &store::ProviderRepositoryRecord,
) -> Result<store::RepositoryProviderLinkRecord, Failure> {
    Ok(gitvane_core::guarded_pull_request::linked_repository_link(
        sql,
        local.admission()?.common(),
        cached,
    )
    .await?)
}

pub async fn run(command: ProviderReviewCommand, target: &Target) -> Result<Output, Failure> {
    if let ProviderReviewCommand::Submit { payload, confirm: Some(token) } = &command {
        let request: ProviderReviewSubmit = parse_payload(payload, INVALID_SUBMISSION)?;
        require_confirmation(token, &request)?;
    }
    let sql = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    let service = Arc::new(provider_service(&sql)?);
    service.restore().await?;
    run_with_service(command, target, service, &sql).await
}

pub async fn run_global(
    command: ProviderReviewCommand,
    global: &GlobalArgs,
) -> Result<Output, Failure> {
    let sql = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    let service = provider_service(&sql)?;
    service.restore().await?;
    let start = match &global.repo {
        Some(repository) => repository.as_path(),
        None => Path::new(CURRENT_DIRECTORY),
    };
    let checkout = (global.remote.is_none() && global.daemon.is_none()).then_some((
        sql.as_ref(),
        start,
        global.repo.is_none(),
    ));
    run_read(command, &service, checkout).await
}

#[derive(Serialize)]
struct ProviderReviewShown {
    #[serde(flatten)]
    detail: ProviderReviewDetail,
    #[serde(flatten)]
    runs: AgentRuns,
}

pub async fn shown_review(
    detail: ProviderReviewDetail,
    checkout: Option<(&store::SqlStore, &Path, bool)>,
) -> Result<Output, Failure> {
    let runs = match checkout {
        Some((sql, start, honor_environment)) => {
            let head = PullRequestRef::Head(detail.request.head_oid.clone());
            AgentRuns::of_checkout(sql, start, honor_environment, head).await
        }
        None => AgentRuns::default(),
    };
    let mut text = views::provider_review(&detail)?;
    for line in runs.lines() {
        text.push_str(&line);
        text.push('\n');
    }
    Output::new("review.provider.show", &ProviderReviewShown { detail, runs }, text)
}

async fn run_read(
    command: ProviderReviewCommand,
    service: &gitvane_core::provider_service::ProviderService,
    checkout: Option<(&store::SqlStore, &Path, bool)>,
) -> Result<Output, Failure> {
    match command {
        ProviderReviewCommand::Show { repository, number } => {
            let repository: ProviderRepository = parse_payload(&repository, INVALID_REPOSITORY)?;
            let detail = get_provider_review_impl(service, repository, number).await?;
            shown_review(detail, checkout).await
        }
        ProviderReviewCommand::Timeline { repository, number } => {
            let repository: ProviderRepository = parse_payload(&repository, INVALID_REPOSITORY)?;
            let detail = get_provider_review_impl(service, repository.clone(), number).await?;
            let timeline = load_provider_review_events_impl(service, repository, number)
                .await?
                .into_available()?;
            let (ci_finished, ci_error) =
                match ci_finished(detail.checks.items.iter(), &detail.request.head_oid) {
                    Ok(finished) => (finished, None),
                    Err(error) => (None, Some(error.to_string())),
                };
            let text =
                views::provider_timeline(&timeline, ci_finished.as_ref(), ci_error.as_deref());
            Output::new(
                "review.provider.timeline",
                &ProviderTimelineReport { timeline, ci_finished, ci_error },
                text,
            )
        }
        ProviderReviewCommand::Page { repository, number, expected_head, section, cursor } => {
            let repository: ProviderRepository = parse_payload(&repository, INVALID_REPOSITORY)?;
            let page = load_provider_review_page_impl(
                service,
                repository,
                number,
                expected_head,
                section.into(),
                cursor,
            )
            .await?;
            let text = match &page {
                ProviderReviewPage::Files(page) => page
                    .items
                    .iter()
                    .map(|item| views::sanitize(&item.path))
                    .collect::<Vec<_>>()
                    .join("\n"),
                ProviderReviewPage::Comments(page) => {
                    views::provider_comment_lines(&page.items)?.join("\n")
                }
                ProviderReviewPage::Checks(page) | ProviderReviewPage::Statuses(page) => page
                    .items
                    .iter()
                    .map(|item| {
                        format!(
                            "{}\t{}",
                            views::sanitize(&item.name),
                            views::sanitize(&item.status)
                        )
                    })
                    .chain(page.only_in_fork().then(|| views::PIPELINE_IN_FORK.to_owned()))
                    .collect::<Vec<_>>()
                    .join("\n"),
            };
            Output::new("review.provider.page", &page, text)
        }
        ProviderReviewCommand::JobLog { payload } => {
            let request: ProviderJobLogRequest = parse_payload(&payload, INVALID_JOB_LOG)?;
            let log = get_provider_job_log_impl(service, request).await?;
            let colour = std::io::stdout().is_terminal()
                && std::env::var_os(NO_COLOR_ENV).is_none_or(|value| value.is_empty());
            let text = log
                .lines
                .iter()
                .map(|line| {
                    if colour {
                        format!("{}{SGR_RESET}", line.text)
                    } else {
                        views::sanitize(&visible_text(&line.text))
                    }
                })
                .collect::<Vec<_>>()
                .join("\n");
            let mut output = Output::new("review.provider.job-log", &log, text)?;
            output.raw_text = colour;
            Ok(output)
        }
        ProviderReviewCommand::Files { .. }
        | ProviderReviewCommand::Submit { .. }
        | ProviderReviewCommand::Comment(_) => {
            Err(Error::Validation { reason: SUBMISSION_ACTION_UNAVAILABLE.to_owned() }.into())
        }
    }
}

async fn run_with_service(
    command: ProviderReviewCommand,
    target: &Target,
    service: Arc<gitvane_core::provider_service::ProviderService>,
    sql: &Arc<store::SqlStore>,
) -> Result<Output, Failure> {
    if command.detached() {
        let checkout = match target {
            Target::Local(local) => {
                Some((sql.as_ref(), Path::new(local.repository_path()?), false))
            }
            Target::Remote(_) => None,
        };
        return run_read(command, &service, checkout).await;
    }
    let local = target.local()?;
    let linked = linked_account(sql, local).await?;
    let cached = linked.cached_repository(sql).await?;
    match command {
        ProviderReviewCommand::Submit { payload, confirm } => {
            let request: ProviderReviewSubmit = parse_payload(&payload, INVALID_SUBMISSION)?;
            let expected_link =
                linked_write_link(sql, local, &linked, &cached, &request.repository).await?;
            match confirm {
                None => {
                    let detail = require_current_submission(&service, &request).await?;
                    numbered_write_preview(
                        "review.provider.submit-preview",
                        request,
                        detail.request.number,
                        &detail.request.title,
                    )
                }
                Some(_) => {
                    require_current_submission(&service, &request).await?;
                    submit_confirmed(
                        service,
                        Arc::clone(sql),
                        local,
                        expected_link,
                        cached,
                        request,
                    )
                    .await
                }
            }
        }
        ProviderReviewCommand::Comment(command) => {
            review_provider_comment::run(command, service, sql, local, &linked, cached).await
        }
        ProviderReviewCommand::Files { repository, number } => {
            let repository: ProviderRepository = parse_payload(&repository, INVALID_REPOSITORY)?;
            require_repository(&repository, &linked, &cached)?;
            let path = local.admission()?.canonical().to_owned();
            list_files((local.scope(), path), &service, sql, repository, number).await
        }
        other => run_read(other, &service, None).await,
    }
}

async fn list_files(
    checkout: (Arc<RepositoryScope>, PathBuf),
    service: &gitvane_core::provider_service::ProviderService,
    sql: &Arc<store::SqlStore>,
    repository: ProviderRepository,
    number: u64,
) -> Result<Output, Failure> {
    let detail = get_provider_review_files_impl(service, repository.clone(), number).await?;
    if let Some(diagnostic) = detail.diagnostics.first() {
        return Err(Error::Validation { reason: diagnostic.message.clone() }.into());
    }
    let request = detail.request;
    let mut files = detail.files.items;
    let mut next = detail.files.next_cursor;
    while let Some(cursor) = next {
        let page = load_provider_review_page_impl(
            service,
            repository.clone(),
            number,
            request.head_oid.clone(),
            ProviderReviewSection::Files,
            cursor,
        )
        .await?;
        let ProviderReviewPage::Files(page) = page else {
            return Err(
                Error::Validation { reason: SUBMISSION_ACTION_UNAVAILABLE.to_owned() }.into()
            );
        };
        files.extend(page.items);
        next = page.next_cursor;
    }
    let left_out = request.changed_files.is_some_and(|total| total > files.len() as u64);
    let completed = if left_out {
        let review = WorkspaceReview {
            connection_id: repository.connection_id,
            remote_id: repository.remote_id,
            full_path: repository.full_path,
            number,
        };
        let range = (request.base_oid, request.head_oid);
        local_files(checkout, service, sql, &review, range, &files).await
    } else {
        Ok(Vec::new())
    };
    let (local_files, local_error) = match completed {
        Ok(found) => (found, None),
        Err(error) => (Vec::new(), Some(error.to_string())),
    };
    let text = files
        .iter()
        .map(|file| views::sanitized_line([file.path.as_str()]))
        .chain(
            local_files
                .iter()
                .map(|file| views::sanitized_line([file.path.as_str(), LOCAL_FILE_MARK])),
        )
        .chain(
            local_error.iter().map(|error| views::sanitized_line([FILES_LEFT_OUT, error.as_str()])),
        )
        .collect::<String>();
    let report = ProviderFilesReport { files, local_files, local_error };
    Output::new(FILES_COMMAND, &report, text)
}

async fn local_files(
    (scope, path): (Arc<RepositoryScope>, PathBuf),
    service: &gitvane_core::provider_service::ProviderService,
    sql: &Arc<store::SqlStore>,
    review: &WorkspaceReview,
    (base_oid, head_oid): (Option<String>, String),
    listed: &[ProviderChangedFile],
) -> Result<Vec<ProviderChangedFile>, Error> {
    let base_oid =
        base_oid.ok_or_else(|| Error::Validation { reason: FILES_BASE_UNKNOWN.to_owned() })?;
    let base_oid =
        prepare_review_comparison(review, base_oid, head_oid.clone(), sql, service, scope).await?;
    let path = path
        .to_str()
        .ok_or_else(|| Error::Validation { reason: FILES_PATH_UNREADABLE.to_owned() })?;
    let found = local_review_files(path, &base_oid, &head_oid)?;
    missing_from_provider(listed, found)
}
