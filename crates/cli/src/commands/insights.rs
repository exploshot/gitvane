use clap::Subcommand;
use workspace_runtime::reads::ReadOperation;

use crate::reply::{Failure, Output};
use crate::target::Target;

const COMMAND: &str = "insights.coupling";
const COUPLING_ABOUT: &str = "Show files that usually change with a repository path";
const READY: &str = "Coupling based on recent commits";
const UNAVAILABLE: &str = "Coupling unavailable";
const PERCENT_SCALE: f64 = 100.0;

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum InsightsCommand {
    #[command(about = COUPLING_ABOUT)]
    Coupling {
        #[arg(value_name = "PATH", value_parser = crate::parse_text)]
        path: String,
    },
}

pub async fn run(command: InsightsCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        InsightsCommand::Coupling { path } => {
            let path = target.path_argument(&path)?;
            let result =
                match target.read(ReadOperation::Coupling { paths: vec![path.clone()] }).await {
                    Ok(result) => result,
                    Err(_) => return unavailable(),
                };
            let report = match result.into_coupling(&[path.clone()]) {
                Ok(report) => report,
                Err(_) => return unavailable(),
            };
            let text = match &report {
                shared_types::repository_insights::CouplingReport::Unavailable { .. } => {
                    UNAVAILABLE.to_owned()
                }
                shared_types::repository_insights::CouplingReport::Ready {
                    unobserved_paths,
                    ..
                } if unobserved_paths.contains(&path) => UNAVAILABLE.to_owned(),
                shared_types::repository_insights::CouplingReport::Ready { relations, .. } => {
                    let mut lines = vec![READY.to_owned()];
                    for relation in relations {
                        let Some(score) = workspace_runtime::repository_insights::relation_score(
                            relation.support,
                            relation.path_commits,
                        ) else {
                            return unavailable();
                        };
                        lines.push(format!(
                            "{}: {:.0}% ({} shared / {} path commits)",
                            relation.companion,
                            score * PERCENT_SCALE,
                            relation.support,
                            relation.path_commits,
                        ));
                    }
                    lines.join("\n")
                }
            };
            Output::new(COMMAND, &report, format!("{text}\n"))
        }
    }
}

pub fn unavailable() -> Result<Output, Failure> {
    let report = shared_types::repository_insights::CouplingReport::Unavailable {
        reason: shared_types::repository_insights::CouplingUnavailableReason::Repository,
    };
    Output::new(COMMAND, &report, format!("{UNAVAILABLE}\n"))
}
