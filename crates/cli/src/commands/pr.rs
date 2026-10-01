use std::sync::Arc;

use clap::Subcommand;
use gitvane_core::cli_provider::{LinkedAccount, resolve_linked_account};
use workspace_runtime::jobs::MutationInterruption;

use crate::commands::transport::TokenArgs;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::{Local, Target};

const LIST_COMMAND: &str = "pr.list";
const SHOW_COMMAND: &str = "pr.show";
const SYNC_COMMAND: &str = "pr.sync";
const LIST_ABOUT: &str = "List cached pull requests for this repository";
const SHOW_ABOUT: &str = "Show a cached pull request by its local id";
const SYNC_ABOUT: &str = "Refresh pull requests from the linked provider";
const SYNC_COMPLETE: &str = "pull request sync completed";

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
}

pub async fn linked_account(
    sql: &store::SqlStore,
    local: &Local,
) -> Result<LinkedAccount, Failure> {
    let discovery = gitvane_core::repository_provider_links::repository_link_discovery(
        local.path(),
        local.admission()?.common(),
    )?;
    Ok(resolve_linked_account(sql, discovery).await?)
}

pub async fn run(command: PrCommand, target: &Target) -> Result<Output, Failure> {
    let local = target.local()?;
    let sql = Arc::new(store::open_peer_sql_store(&data_dir::app_data_dir()?)?);
    let linked = linked_account(&sql, local).await?;
    match command {
        PrCommand::List { page, limit } => {
            let result = linked.list(&sql, page, limit).await?;
            Output::new(LIST_COMMAND, &result, crate::views::pull_request_list(&result))
        }
        PrCommand::Show { id } => {
            let result = linked.show(&sql, id).await?;
            Output::new(SHOW_COMMAND, &result, crate::views::pull_request_show(&result))
        }
        PrCommand::Sync { token } => {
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
    }
}
