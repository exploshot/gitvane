use std::io::IsTerminal;
use std::sync::Arc;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use clap::Subcommand;
use gitvane_core::ci_finished::{CiFinished, ci_finished};
use gitvane_core::provider_commands::{
    ProviderCommandSource, get_provider_job_log_impl, get_provider_review_impl,
    load_provider_review_events_impl, load_provider_review_page_impl, submit_provider_review_impl,
};
use providers::contract::dto::visible_text;
use providers::transport::SpendCaller;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use shared_errors::{Error, ErrorClass};
use shared_types::provider::{
    ProviderJobLogRequest, ProviderPullRequestTimeline, ProviderRepository, ProviderReviewDetail,
    ProviderReviewPage, ProviderReviewSection, ProviderReviewSubmit,
};

use crate::commands::pr::linked_account;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::{Local, Target};
use crate::views;
use workspace_runtime::jobs::MutationInterruption;

use super::review::parse_payload;
use super::review_provider_comment::{self, CommentWriteCommand};

const INVALID_REPOSITORY: &str = "provider review repository is invalid";
const INVALID_SUBMISSION: &str = "provider review submission is invalid";
const INVALID_JOB_LOG: &str = "provider review job log request is invalid";
const REPOSITORY_MISMATCH: &str = "provider review repository does not match the linked checkout";
const SUBMISSION_CONFIRMATION_INVALID: &str = "provider review confirmation token is invalid";
const SUBMISSION_CONFIRMATION_MISMATCH: &str =
    "provider review confirmation token names another submission";
const SUBMISSION_HEAD_CHANGED: &str = "provider review head changed before submission";
const SUBMISSION_ACTION_UNAVAILABLE: &str = "provider review action is unavailable";
const SUBMIT_COMMAND: &str = "review.provider.submit";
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum ReviewSectionArg {
    Files,
    Comments,
    Checks,
    Statuses,
}

impl From<ReviewSectionArg> for ProviderReviewSection {
    fn from(value: ReviewSectionArg) -> Self {
        match value {
            ReviewSectionArg::Files => Self::Files,
            ReviewSectionArg::Comments => Self::Comments,
            ReviewSectionArg::Checks => Self::Checks,
            ReviewSectionArg::Statuses => Self::Statuses,
        }
    }
}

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

pub(super) fn submission_output(
    command: &'static str,
    receipt: shared_types::provider::ProviderReviewReceipt,
) -> Result<Output, Failure> {
    let confirmed = receipt.confirmed;
    let output = Output::new(command, &receipt, format!("{}\n", views::sanitize(&receipt.detail)))?;
    if confirmed { Ok(output) } else { Ok(output.with_exit_class(ErrorClass::Conflict)) }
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
    local
        .stack_mutation(MutationInterruption::Unsupported, move |_, context| {
            context.checkpoint()?;
            let _guard = gitvane_core::stack_journal::block_on(
                sql.lock_provider_repository(expected_link.provider_repository_id.clone()),
            )?;
            let current_link = gitvane_core::stack_journal::block_on(
                sql.find_repository_provider_link_by_local_repository(
                    expected_link.local_repository_id.clone(),
                ),
            )?;
            let current_repository = gitvane_core::stack_journal::block_on(
                sql.find_provider_repository(expected_link.provider_repository_id.clone()),
            )?;
            if current_link.as_ref() != Some(&expected_link)
                || current_repository.as_ref() != Some(&cached)
            {
                return Err(Error::Validation { reason: REPOSITORY_MISMATCH.to_owned() });
            }
            context.checkpoint()?;
            gitvane_core::stack_journal::block_on(write())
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
    let admission = local.admission()?;
    let expected_link = sql
        .find_repository_provider_link_by_provider_repository(cached.id.clone())
        .await?
        .ok_or_else(|| Error::Validation { reason: REPOSITORY_MISMATCH.to_owned() })?;
    let expected_local = sql
        .find_repository(expected_link.local_repository_id.clone())
        .await?
        .ok_or_else(|| Error::Validation { reason: REPOSITORY_MISMATCH.to_owned() })?;
    if expected_local.canonical_git_dir.as_str()
        != admission
            .common()
            .to_str()
            .ok_or_else(|| Error::Validation { reason: REPOSITORY_MISMATCH.to_owned() })?
    {
        return Err(Error::Validation { reason: REPOSITORY_MISMATCH.to_owned() }.into());
    }
    Ok(expected_link)
}

pub async fn run(command: ProviderReviewCommand, target: &Target) -> Result<Output, Failure> {
    if let ProviderReviewCommand::Submit { payload, confirm: Some(token) } = &command {
        let request: ProviderReviewSubmit = parse_payload(payload, INVALID_SUBMISSION)?;
        require_confirmation(token, &request)?;
    }
    let sql = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    let service = Arc::new(
        gitvane_core::provider_service::ProviderService::new(Arc::clone(&sql), Arc::clone(&sql))?
            .with_caller(SpendCaller::Cli),
    );
    service.restore().await?;
    run_with_service(command, target, service, &sql).await
}

pub async fn run_global(command: ProviderReviewCommand) -> Result<Output, Failure> {
    let sql = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    let service =
        gitvane_core::provider_service::ProviderService::new(Arc::clone(&sql), Arc::clone(&sql))?
            .with_caller(SpendCaller::Cli);
    service.restore().await?;
    run_read(command, &service).await
}

async fn run_read(
    command: ProviderReviewCommand,
    service: &gitvane_core::provider_service::ProviderService,
) -> Result<Output, Failure> {
    match command {
        ProviderReviewCommand::Show { repository, number } => {
            let repository: ProviderRepository = parse_payload(&repository, INVALID_REPOSITORY)?;
            let detail = get_provider_review_impl(service, repository, number).await?;
            let text = views::provider_review(&detail)?;
            Output::new("review.provider.show", &detail, text)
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
        ProviderReviewCommand::Submit { .. } | ProviderReviewCommand::Comment(_) => {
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
        return run_read(command, &service).await;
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
                    let token = confirmation_token(&request)?;
                    let preview = ProviderWritePreview { request, confirmation_token: token };
                    Output::new(
                        "review.provider.submit-preview",
                        &preview,
                        format!(
                            "#{}\t{}\nconfirm\t{}\n",
                            detail.request.number,
                            views::sanitize(&detail.request.title),
                            preview.confirmation_token
                        ),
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
        other => run_read(other, &service).await,
    }
}
