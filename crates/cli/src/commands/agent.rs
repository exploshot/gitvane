use crate::reply::{Failure, Output};
use crate::target::Target;
use clap::Subcommand;
use serde::Serialize;

const LIST_COMMAND: &str = "agent.lease.list";
const BREAK_COMMAND: &str = "agent.lease.break";
const LEASE_ABOUT: &str = "Inspect or break agent worktree leases on a remote daemon";
const BREAK_REQUESTED: &str = "lease break requested\n";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum AgentCommand {
    #[command(about = LEASE_ABOUT)]
    Lease {
        #[command(subcommand)]
        command: AgentLeaseCommand,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum AgentLeaseCommand {
    List,
    Break {
        #[arg(value_parser = crate::parse_text)]
        lease_id: String,
    },
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct BrokenLease {
    lease_id: String,
}

pub async fn run(command: AgentCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        AgentCommand::Lease { command: AgentLeaseCommand::List } => {
            let leases = target.agent_leases().await?;
            let text = leases
                .iter()
                .map(|lease| {
                    format!("{} {} {}\n", lease.lease_id, lease.worktree_path, lease.owner)
                })
                .collect();
            Output::new(LIST_COMMAND, &leases, text)
        }
        AgentCommand::Lease { command: AgentLeaseCommand::Break { lease_id } } => {
            target.break_agent_lease(&lease_id).await?;
            Output::new(BREAK_COMMAND, &BrokenLease { lease_id }, BREAK_REQUESTED.to_owned())
        }
    }
}
