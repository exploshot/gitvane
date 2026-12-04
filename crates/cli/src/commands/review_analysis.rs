use std::path::PathBuf;
use std::sync::Arc;

use clap::Subcommand;
use gitvane_core::review_analysis::{
    get_review_analysis_manifest, get_review_analysis_page, get_review_file_diff_for_review,
    rank_pull_request_inbox, resolve_review_pull_request_id,
};
use providers::transport::SpendCaller;
use shared_errors::Error;
use shared_types::{ReviewAnalysisScope, WorkspaceReview};
use workspace_runtime::repository_scope::RepositoryScope;

use crate::GlobalArgs;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::views;

use super::review::parse_payload;

const INVALID_REVIEW: &str = "review identity is invalid";
const INVALID_SCOPE: &str = "review analysis scope is invalid";
const DIFF_UNAVAILABLE: &str = "review diff is unavailable\n";
const PROGRESS_UNAVAILABLE: &str = "review precompute progress is unavailable";
const CURRENT_DIRECTORY_OPERATION: &str = "review_analysis_current_directory";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum AnalysisCommand {
    #[command(about = "Start review analysis")]
    Start {
        #[arg(long, value_parser = crate::parse_text, help = "JSON review selection")]
        review: String,
    },
    #[command(about = "Resolve a review analysis selection")]
    Resolve {
        #[arg(long, value_parser = crate::parse_text, help = "JSON review selection")]
        review: String,
    },
    #[command(about = "Read the review analysis manifest")]
    Manifest {
        #[arg(long, value_parser = crate::parse_text, help = "JSON review selection")]
        review: String,
    },
    #[command(about = "Read a page of review analysis")]
    Page {
        #[arg(long, value_parser = crate::parse_text, help = "JSON review selection")]
        review: String,
        #[arg(long, help = "File page number to read")]
        ordinal: u32,
    },
    #[command(about = "Rank review analysis findings")]
    Rank,
    #[command(about = "Read a file diff from review analysis")]
    FileDiff {
        #[arg(long, value_parser = crate::parse_text, help = "JSON review analysis scope")]
        scope: String,
        #[arg(long, value_parser = crate::parse_text, help = "Review file to inspect")]
        file_id: String,
    },
    #[command(about = "Read review analysis progress")]
    Progress {
        #[arg(long, value_parser = crate::parse_text, help = "JSON review selection")]
        review: String,
        #[arg(long, value_parser = crate::parse_text, help = "Commit at the review head")]
        head_oid: String,
    },
}

impl AnalysisCommand {
    pub fn detached(&self) -> bool {
        true
    }
}

fn service(
    sql: &Arc<store::SqlStore>,
) -> Result<gitvane_core::provider_service::ProviderService, Error> {
    gitvane_core::provider_service::ProviderService::new(Arc::clone(sql), Arc::clone(sql))
        .map(|service| service.with_caller(SpendCaller::Cli))
}

async fn repository_scope(global: &GlobalArgs) -> Result<Arc<RepositoryScope>, Failure> {
    if global.remote.is_some() {
        return Ok(Arc::new(RepositoryScope::default()));
    }
    if global.repo.is_none() {
        let current = std::env::current_dir().map_err(|error| Error::Repo {
            operation: CURRENT_DIRECTORY_OPERATION,
            path: None,
            detail: error.to_string(),
        })?;
        match git_engine::discover_repository_root(&current, true) {
            Ok(_) => {}
            Err(Error::RepositoryNotFound { .. }) => {
                return Ok(Arc::new(RepositoryScope::default()));
            }
            Err(error) => return Err(error.into()),
        }
    }
    let target = Target::open(global).await?;
    let scope = target.local()?.scope();
    target.close().await?;
    Ok(scope)
}

pub async fn run_global(command: AnalysisCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    let app_data_dir = data_dir::app_data_dir()?;
    let sql = Arc::new(store::open_peer_sql_store(&app_data_dir)?);
    let service = service(&sql)?;
    service.restore().await?;
    let scope =
        if matches!(&command, AnalysisCommand::Start { .. } | AnalysisCommand::FileDiff { .. }) {
            repository_scope(global).await?
        } else {
            Arc::new(RepositoryScope::default())
        };
    run_with_context(command, app_data_dir, &sql, &service, scope).await
}

pub async fn run_with_context(
    command: AnalysisCommand,
    app_data_dir: PathBuf,
    sql: &Arc<store::SqlStore>,
    service: &gitvane_core::provider_service::ProviderService,
    repository_scope: Arc<RepositoryScope>,
) -> Result<Output, Failure> {
    match command {
        AnalysisCommand::Start { review } => {
            let review: WorkspaceReview = parse_payload(&review, INVALID_REVIEW)?;
            let manifest = gitvane_core::review_analysis_start::start_review_analysis(
                review,
                app_data_dir,
                sql,
                service,
                repository_scope,
                gitvane_core::review_analysis_start::ReviewObservers {
                    progress: Arc::new(|_| Ok(())),
                    pages: None,
                },
                None,
            )
            .await?;
            let text = format!(
                "{}\n{} files\n",
                views::sanitize(&manifest.summary),
                manifest.file_ids.len()
            );
            Output::new("review.analysis.start", &manifest, text)
        }
        AnalysisCommand::Manifest { review } => {
            let review: WorkspaceReview = parse_payload(&review, INVALID_REVIEW)?;
            let manifest = get_review_analysis_manifest(&review, sql, service).await?;
            let text = format!(
                "{}\n{} files\n",
                views::sanitize(&manifest.summary),
                manifest.file_ids.len()
            );
            Output::new("review.analysis.manifest", &manifest, text)
        }
        AnalysisCommand::Resolve { review } => {
            let review: WorkspaceReview = parse_payload(&review, INVALID_REVIEW)?;
            let id = resolve_review_pull_request_id(&review, sql, service).await?;
            Output::new("review.analysis.resolve", &id, format!("{}\n", views::sanitize(&id)))
        }
        AnalysisCommand::Page { review, ordinal } => {
            let review: WorkspaceReview = parse_payload(&review, INVALID_REVIEW)?;
            let page = get_review_analysis_page(&review, ordinal, sql, service).await?;
            let text = page
                .files
                .iter()
                .map(|file| views::sanitize(&file.path))
                .collect::<Vec<_>>()
                .join("\n");
            Output::new("review.analysis.page", &page, text)
        }
        AnalysisCommand::Rank => {
            let ranking = rank_pull_request_inbox(sql, service).await?;
            let text = ranking
                .rows
                .iter()
                .map(|row| {
                    format!("{}\t{}", row.rank_score, views::sanitize(&row.row.pull_request.title))
                })
                .collect::<Vec<_>>()
                .join("\n");
            Output::new("review.analysis.rank", &ranking, text)
        }
        AnalysisCommand::Progress { review, head_oid } => {
            let review: WorkspaceReview = parse_payload(&review, INVALID_REVIEW)?;
            let progress =
                gitvane_core::review_analysis::get_review_precompute_progress_from_source(
                    &review,
                    &head_oid,
                    &app_data_dir,
                    sql,
                    service,
                )
                .await?;
            let text = match &progress {
                Some(value) => format!("{:?}\n", value.phase),
                None => format!("{PROGRESS_UNAVAILABLE}\n"),
            };
            Output::new("review.analysis.progress", &progress, text)
        }
        AnalysisCommand::FileDiff { scope, file_id } => {
            let scope: ReviewAnalysisScope = parse_payload(&scope, INVALID_SCOPE)?;
            let diff = get_review_file_diff_for_review(
                scope,
                file_id,
                app_data_dir,
                sql,
                service,
                repository_scope,
                Arc::new(|| Ok(())),
            )
            .await?;
            let text = match &diff {
                Some(file) => views::diff_patch(std::slice::from_ref(file)),
                None => DIFF_UNAVAILABLE.to_owned(),
            };
            Output::new("review.analysis.file-diff", &diff, text)
        }
    }
}
