use std::sync::Arc;

use clap::Subcommand;
use gitvane_core::review_analysis::{
    get_review_analysis_manifest, get_review_analysis_page, get_review_file_diff_for_checkout,
    rank_pull_request_inbox, resolve_review_pull_request_id,
};
use shared_errors::Error;
use shared_types::{ReviewAnalysisScope, WorkspaceReview};

use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::views;

use super::review::parse_payload;

const INVALID_REVIEW: &str = "review identity is invalid";
const INVALID_SCOPE: &str = "review analysis scope is invalid";
const CHECKOUT_PATH_INVALID: &str = "repository path is not UTF-8";
const DIFF_UNAVAILABLE: &str = "review diff is unavailable for the current checkout\n";
const PROGRESS_UNAVAILABLE: &str = "review precompute progress is unavailable in this process";
const PROGRESS_HEAD_MISMATCH: &str =
    "review precompute head does not match the cached pull request";

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct ReviewProgressUnavailable {
    state: &'static str,
    reason: &'static str,
}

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
        !matches!(self, Self::FileDiff { .. })
    }
}

fn service(
    sql: &Arc<store::SqlStore>,
) -> Result<gitvane_core::provider_service::ProviderService, Error> {
    gitvane_core::provider_service::ProviderService::new(Arc::clone(sql), Arc::clone(sql))
}

pub async fn run_global(command: AnalysisCommand) -> Result<Output, Failure> {
    let start = matches!(&command, AnalysisCommand::Start { .. });
    let sql = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    let service = service(&sql)?;
    service.restore().await?;
    match command {
        AnalysisCommand::Start { review } | AnalysisCommand::Manifest { review } => {
            let review: WorkspaceReview = parse_payload(&review, INVALID_REVIEW)?;
            let manifest = get_review_analysis_manifest(&review, &sql, &service).await?;
            let text = format!(
                "{}\n{} files\n",
                views::sanitize(&manifest.summary),
                manifest.file_ids.len()
            );
            let operation =
                if start { "review.analysis.start" } else { "review.analysis.manifest" };
            Output::new(operation, &manifest, text)
        }
        AnalysisCommand::Resolve { review } => {
            let review: WorkspaceReview = parse_payload(&review, INVALID_REVIEW)?;
            let id = resolve_review_pull_request_id(&review, &sql, &service).await?;
            Output::new("review.analysis.resolve", &id, format!("{}\n", views::sanitize(&id)))
        }
        AnalysisCommand::Page { review, ordinal } => {
            let review: WorkspaceReview = parse_payload(&review, INVALID_REVIEW)?;
            let page = get_review_analysis_page(&review, ordinal, &sql, &service).await?;
            let text = page
                .files
                .iter()
                .map(|file| views::sanitize(&file.path))
                .collect::<Vec<_>>()
                .join("\n");
            Output::new("review.analysis.page", &page, text)
        }
        AnalysisCommand::Rank => {
            let ranking = rank_pull_request_inbox(&sql, &service).await?;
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
            let (_, _, record) =
                gitvane_core::review_analysis::resolve_review_record(&review, &sql, &service)
                    .await?;
            if record.head_oid.as_str() != head_oid {
                return Err(Error::Validation { reason: PROGRESS_HEAD_MISMATCH.to_owned() }.into());
            }
            let progress =
                ReviewProgressUnavailable { state: "unavailable", reason: PROGRESS_UNAVAILABLE };
            Output::new("review.analysis.progress", &progress, format!("{PROGRESS_UNAVAILABLE}\n"))
        }
        AnalysisCommand::FileDiff { .. } => {
            Err(Error::Validation { reason: DIFF_UNAVAILABLE.to_owned() }.into())
        }
    }
}

pub async fn run_local(command: AnalysisCommand, target: &Target) -> Result<Output, Failure> {
    let AnalysisCommand::FileDiff { scope, file_id } = command else {
        return run_global(command).await;
    };
    let local = target.local()?;
    let scope: ReviewAnalysisScope = parse_payload(&scope, INVALID_SCOPE)?;
    let sql = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    let service = service(&sql)?;
    service.restore().await?;
    let repo_path = local
        .path()
        .to_str()
        .ok_or_else(|| Error::Validation { reason: CHECKOUT_PATH_INVALID.to_owned() })?
        .to_owned();
    let diff = get_review_file_diff_for_checkout(scope, file_id, repo_path, &sql, &service).await?;
    let text = match &diff {
        Some(file) => views::diff_patch(std::slice::from_ref(file)),
        None => DIFF_UNAVAILABLE.to_owned(),
    };
    Output::new("review.analysis.file-diff", &diff, text)
}
