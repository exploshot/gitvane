use std::sync::Arc;

use clap::Subcommand;
use gitvane_core::review_marks::{
    clear_review_mark_impl, list_review_marks_impl, set_review_mark_impl,
};
use shared_types::review_marks::ReviewMarkRequest;
use shared_types::{ReviewAnalysisScope, WorkspaceReview};

use crate::copy;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::views;

use super::review::parse_payload;

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ReviewMarkCommand {
    #[command(about = "Set a review mark")]
    Set {
        #[arg(long, value_parser = crate::parse_text, help = "JSON payload for this operation")]
        payload: String,
    },
    #[command(about = "Clear a review mark")]
    Clear {
        #[arg(long, value_parser = crate::parse_text, help = "JSON payload for this operation")]
        payload: String,
    },
    #[command(about = "List review marks")]
    List {
        #[arg(long, value_parser = crate::parse_text, help = "JSON review selection")]
        review: String,
        #[arg(long, value_parser = crate::parse_text, help = "JSON scope for review marks")]
        scope: String,
    },
}

pub async fn run(command: ReviewMarkCommand) -> Result<Output, Failure> {
    let sql = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    let service = super::pr::provider_service(&sql)?;
    service.restore().await?;
    run_with_context(command, &sql, &service).await
}

pub async fn run_with_context(
    command: ReviewMarkCommand,
    sql: &Arc<store::SqlStore>,
    service: &gitvane_core::provider_service::ProviderService,
) -> Result<Output, Failure> {
    match command {
        ReviewMarkCommand::Set { payload } => {
            let request: ReviewMarkRequest = parse_payload(&payload, &copy::REVIEW_MARK_INVALID)?;
            let marks = set_review_mark_impl(sql, service, request).await?;
            Output::new(
                "review.mark.set",
                &marks,
                format!("{}\n", copy::review_mark_count(marks.current.len())),
            )
        }
        ReviewMarkCommand::Clear { payload } => {
            let request: ReviewMarkRequest = parse_payload(&payload, &copy::REVIEW_MARK_INVALID)?;
            let marks = clear_review_mark_impl(sql, service, request).await?;
            Output::new(
                "review.mark.clear",
                &marks,
                format!("{}\n", copy::review_mark_count(marks.current.len())),
            )
        }
        ReviewMarkCommand::List { review, scope } => {
            let review: WorkspaceReview = parse_payload(&review, &copy::REVIEW_IDENTITY_INVALID)?;
            let scope: ReviewAnalysisScope = parse_payload(&scope, &copy::REVIEW_SCOPE_INVALID)?;
            let marks = list_review_marks_impl(sql, service, &review, scope).await?;
            let text = marks
                .current
                .iter()
                .map(|mark| views::sanitize(&format!("{:?}", mark.node_id)))
                .collect::<Vec<_>>()
                .join("\n");
            Output::new("review.mark.list", &marks, text)
        }
    }
}
