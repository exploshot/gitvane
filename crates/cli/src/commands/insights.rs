use clap::Subcommand;
use shared_types::{PrInsightsUnavailableReason, RepositoryPrInsightsState};

use crate::GlobalArgs;
use crate::data_dir;
use crate::reply::{Failure, Output};

const PRS_COMMAND: &str = "insights.prs";
const AVAILABLE_TEXT: &str = "Repository pull request insights are available.\n";
const UNAVAILABLE_TEXT: &str = "Repository pull request insights are unavailable.\n";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum InsightsCommand {
    #[command(about = "Summarize synced pull request flow for this repository")]
    Prs,
}

pub async fn run(command: InsightsCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    match command {
        InsightsCommand::Prs => prs(global).await,
    }
}

async fn prs(global: &GlobalArgs) -> Result<Output, Failure> {
    let state = if global.remote.is_some() {
        RepositoryPrInsightsState::Unavailable {
            reason: PrInsightsUnavailableReason::RemoteSession,
        }
    } else {
        let path = match &global.repo {
            Some(path) => Some(path.clone()),
            None => std::env::current_dir().ok(),
        };
        match path {
            Some(path)
                if path
                    .to_str()
                    .and_then(|raw| git_engine::repository_identity(raw).ok())
                    .is_none() =>
            {
                RepositoryPrInsightsState::Unavailable {
                    reason: PrInsightsUnavailableReason::Repository,
                }
            }
            Some(path) => match data_dir::app_data_dir().and_then(|directory| {
                let sql = store::open_peer_sql_store(&directory)?;
                let instance = store::CacheInstance::cli()?;
                let (cache, _) = store::open_cache_store(&directory, &instance)?;
                Ok((sql, cache))
            }) {
                Ok((sql, cache)) => {
                    workspace_runtime::pr_flow_insights::load(&path, &sql, &cache).await
                }
                Err(_) => RepositoryPrInsightsState::Unavailable {
                    reason: PrInsightsUnavailableReason::Store,
                },
            },
            None => RepositoryPrInsightsState::Unavailable {
                reason: PrInsightsUnavailableReason::Repository,
            },
        }
    };
    let text = match &state {
        RepositoryPrInsightsState::Available { .. } => AVAILABLE_TEXT,
        RepositoryPrInsightsState::Unavailable { .. } => UNAVAILABLE_TEXT,
    };
    Output::new(PRS_COMMAND, &state, text.to_owned())
}
