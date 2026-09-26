use std::sync::Arc;

use clap::Subcommand;
use serde::de::DeserializeOwned;
use shared_errors::Error;
use shared_types::review_draft_ipc::{SaveReviewDraftRequest, SubmitReviewDraftRequest};
use workspace_runtime::jobs::MutationInterruption;

use crate::commands::pr::linked_account;
use crate::commands::transport::TokenArgs;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Target;

const DRAFT_COMMAND: &str = "review.draft";
const SUBMIT_COMMAND: &str = "review.submit";
const DRAFT_ABOUT: &str = "Save a review draft from a JSON payload";
const SUBMIT_ABOUT: &str = "Submit a saved review draft from a JSON payload";
const INVALID_DRAFT: &str = "review draft payload is invalid";
const INVALID_SUBMISSION: &str = "review submission payload is invalid";
const DRAFT_SAVED: &str = "review draft saved";
const REVIEW_SUBMITTED: &str = "review submission completed";

fn parse_payload<T: DeserializeOwned>(payload: &str, label: &str) -> Result<T, Error> {
    let mut deserializer = serde_json::Deserializer::from_str(payload);
    let request = serde_path_to_error::deserialize(&mut deserializer)
        .map_err(|error| Error::Validation { reason: format!("{label}: {error}") })?;
    deserializer
        .end()
        .map_err(|error| Error::Validation { reason: format!("{label}: {error}") })?;
    Ok(request)
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ReviewCommand {
    #[command(about = DRAFT_ABOUT)]
    Draft {
        #[arg(help = "JSON review draft request", long, value_name = "JSON", value_parser = crate::parse_text)]
        payload: String,
    },
    #[command(about = SUBMIT_ABOUT)]
    Submit {
        #[arg(help = "JSON review submission request", long, value_name = "JSON", value_parser = crate::parse_text)]
        payload: String,
        #[command(flatten)]
        token: TokenArgs,
    },
}

pub async fn run(command: ReviewCommand, target: &Target) -> Result<Output, Failure> {
    let local = target.local()?;
    let sql = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    match command {
        ReviewCommand::Draft { payload } => {
            let request: SaveReviewDraftRequest = parse_payload(&payload, INVALID_DRAFT)?;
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
            Output::new(DRAFT_COMMAND, &result, DRAFT_SAVED.to_owned())
        }
        ReviewCommand::Submit { payload, token } => {
            let request: SubmitReviewDraftRequest = parse_payload(&payload, INVALID_SUBMISSION)?;
            let linked = linked_account(&sql, local).await?;
            let connection = linked.connect(token.provider_token(&linked.profile)?)?;
            let common = local.admission()?.common().to_path_buf();
            let sql = Arc::clone(&sql);
            let result = local
                .stack_mutation(MutationInterruption::Unsupported, move |_canonical, context| {
                    context.checkpoint()?;
                    gitvane_core::stack_journal::block_on(linked.submit_draft(
                        &connection,
                        &sql,
                        &common,
                        request,
                    ))
                })
                .await?;
            Output::new(SUBMIT_COMMAND, &result, REVIEW_SUBMITTED.to_owned())
        }
    }
}
