use std::path::PathBuf;
use std::sync::Arc;

use clap::Subcommand;
use gitvane_core::review_analysis::{
    get_review_analysis_manifest, get_review_analysis_page, get_review_file_diff_for_review,
    rank_pull_request_inbox, resolve_review_pull_request_id,
};
use shared_errors::Error;
use shared_types::{ReviewAnalysisScope, WorkspaceReview};

use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::views;

use super::review::parse_payload;

const INVALID_REVIEW: &str = "review identity is invalid";
const INVALID_SCOPE: &str = "review analysis scope is invalid";
const DIFF_UNAVAILABLE: &str = "review diff is unavailable\n";
const PROGRESS_UNAVAILABLE: &str = "review precompute progress is unavailable";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum AnalysisCommand {
    Start {
        #[arg(long, value_parser = crate::parse_text)]
        review: String,
    },
    Resolve {
        #[arg(long, value_parser = crate::parse_text)]
        review: String,
    },
    Manifest {
        #[arg(long, value_parser = crate::parse_text)]
        review: String,
    },
    Page {
        #[arg(long, value_parser = crate::parse_text)]
        review: String,
        #[arg(long)]
        ordinal: u32,
    },
    Rank,
    FileDiff {
        #[arg(long, value_parser = crate::parse_text)]
        scope: String,
        #[arg(long, value_parser = crate::parse_text)]
        file_id: String,
    },
    Progress {
        #[arg(long, value_parser = crate::parse_text)]
        review: String,
        #[arg(long, value_parser = crate::parse_text)]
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
}

pub async fn run_global(command: AnalysisCommand) -> Result<Output, Failure> {
    let app_data_dir = data_dir::app_data_dir()?;
    let sql = Arc::new(store::open_peer_sql_store(&app_data_dir)?);
    let service = service(&sql)?;
    service.restore().await?;
    run_with_context(command, app_data_dir, &sql, &service).await
}

pub async fn run_with_context(
    command: AnalysisCommand,
    app_data_dir: PathBuf,
    sql: &Arc<store::SqlStore>,
    service: &gitvane_core::provider_service::ProviderService,
) -> Result<Output, Failure> {
    match command {
        AnalysisCommand::Start { review } => {
            let review: WorkspaceReview = parse_payload(&review, INVALID_REVIEW)?;
            let manifest = gitvane_core::review_analysis_start::start_review_analysis(
                review,
                app_data_dir,
                sql,
                service,
                Arc::new(|_| Ok(())),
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
                Arc::new(workspace_runtime::repository_scope::RepositoryScope::default()),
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
