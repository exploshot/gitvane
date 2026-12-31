use crate::commands::remote_worker::WorkerCommand;
use crate::commands::transport::TokenArgs;
use crate::copy;
use crate::data_dir;
use crate::reply::{
    Failure, Output, expect_mutation, expect_read, expect_variant, result_mismatch,
};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use serde::Serialize;
use shared_errors::{AutomaticFetchQuestion, Error};
use shared_types::automatic_fetch::AutomaticFetchChoice;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::transport::{TransportOperation, TransportResult};

const LIST_ABOUT: &str = "List configured remotes";
const LIST_COMMAND: &str = "remote.list";
const SHOW_ABOUT: &str = "Show one remote's URLs, branches, and configuration";
const SHOW_COMMAND: &str = "remote.show";
const SHOW_OPERATION: &str = "remote_show";
const WORKER_COMMAND: &str = "remote.worker";
const WORKER_ABOUT: &str = "List, launch and follow workers on a connected host";
const TIP_ABOUT: &str = "Print the object ID a remote branch currently advertises";
const TIP_COMMAND: &str = "remote.tip";
const LS_REMOTE_COMMAND: &str = "ls-remote";
const ADD_ABOUT: &str = "Add a remote";
const REMOVE_ABOUT: &str = "Remove a remote";
const RENAME_ABOUT: &str = "Rename a remote";
const SET_URL_ABOUT: &str = "Change the address of a remote";
const ADD_COMMAND: &str = "remote.add";
const REMOVE_COMMAND: &str = "remote.remove";
const RENAME_COMMAND: &str = "remote.rename";
const SET_URL_COMMAND: &str = "remote.set-url";
const ADD_OPERATION: &str = "remote_add";
const REMOVE_OPERATION: &str = "remote_remove";
const RENAME_OPERATION: &str = "remote_rename";
const SET_URL_OPERATION: &str = "remote_set_url";
const AUTO_FETCH_ABOUT: &str = "Show or change whether a remote is fetched automatically";
const AUTO_FETCH_COMMAND: &str = "remote.auto-fetch";
const DIGEST_VALUE: &str = "DIGEST";
const ANSWER_GROUP: &str = "answer";
const ALLOW_MISMATCH: &str =
    "what this remote would run is not what that digest was shown for; look at it again";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum RemoteCommand {
    #[command(about = LIST_ABOUT)]
    List,
    #[command(about = SHOW_ABOUT)]
    Show {
        #[arg(help = "Remote to inspect", value_parser = crate::parse_text)]
        name: String,
    },
    #[command(about = TIP_ABOUT)]
    Tip {
        #[arg(help = "Remote to query", value_name = super::REMOTE_VALUE, value_parser = crate::parse_text)]
        remote_name: String,
        #[arg(help = "Branch whose advertised tip to read", value_parser = crate::parse_text)]
        branch: String,
        #[command(flatten)]
        token: TokenArgs,
    },
    #[command(about = ADD_ABOUT)]
    Add {
        #[arg(help = "Name of the new remote", value_parser = crate::parse_text)]
        name: String,
        #[arg(help = "URL of the new remote", value_parser = crate::parse_text)]
        url: String,
    },
    #[command(about = REMOVE_ABOUT)]
    Remove {
        #[arg(help = "Remote to remove", value_parser = crate::parse_text)]
        name: String,
    },
    #[command(about = RENAME_ABOUT)]
    Rename {
        #[arg(help = "Current remote name", value_parser = crate::parse_text)]
        old_name: String,
        #[arg(help = "New remote name", value_parser = crate::parse_text)]
        new_name: String,
    },
    #[command(about = SET_URL_ABOUT)]
    SetUrl {
        #[arg(help = "Remote to change", value_parser = crate::parse_text)]
        name: String,
        #[arg(help = "New URL of the remote", value_parser = crate::parse_text)]
        url: String,
    },
    #[command(about = AUTO_FETCH_ABOUT)]
    AutoFetch {
        #[arg(help = "Remote to look at or change", value_parser = crate::parse_text)]
        name: String,
        #[arg(help = "Fetch automatically, as shown with this digest", long, value_name = DIGEST_VALUE, group = ANSWER_GROUP)]
        allow: Option<String>,
        #[arg(help = "Only ever fetch this remote by hand", long, group = ANSWER_GROUP)]
        by_hand: bool,
        #[arg(help = "Forget the answer and ask again when needed", long, group = ANSWER_GROUP)]
        ask: bool,
    },
    #[command(about = WORKER_ABOUT)]
    Worker {
        #[command(subcommand)]
        command: WorkerCommand,
    },
}

pub async fn run(command: RemoteCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        RemoteCommand::List => list(target).await,
        RemoteCommand::Show { name } => show(target, name).await,
        RemoteCommand::Tip { remote_name, branch, token } => {
            tip(target, remote_name, branch, &token).await
        }
        RemoteCommand::Add { name, url } => {
            let result = target.mutate(MutationOperation::AddRemote { name, url }).await?;
            expect_mutation!(&result, AddRemote(outcome), ADD_COMMAND);
            mutation_output(ADD_COMMAND, ADD_OPERATION, &result, outcome)
        }
        RemoteCommand::Remove { name } => {
            let result = target.mutate(MutationOperation::RemoveRemote { name }).await?;
            expect_mutation!(&result, RemoveRemote(outcome), REMOVE_COMMAND);
            mutation_output(REMOVE_COMMAND, REMOVE_OPERATION, &result, outcome)
        }
        RemoteCommand::Rename { old_name, new_name } => {
            let result =
                target.mutate(MutationOperation::RenameRemote { old_name, new_name }).await?;
            expect_mutation!(&result, RenameRemote(outcome), RENAME_COMMAND);
            mutation_output(RENAME_COMMAND, RENAME_OPERATION, &result, outcome)
        }
        RemoteCommand::SetUrl { name, url } => {
            let result = target.mutate(MutationOperation::SetRemoteUrl { name, url }).await?;
            expect_mutation!(&result, SetRemoteUrl(outcome), SET_URL_COMMAND);
            mutation_output(SET_URL_COMMAND, SET_URL_OPERATION, &result, outcome)
        }
        RemoteCommand::AutoFetch { name, allow, by_hand, ask } => {
            auto_fetch(target, name, allow, by_hand, ask)
        }
        RemoteCommand::Worker { .. } => Err(result_mismatch(WORKER_COMMAND)),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AutoFetchReport {
    remote: String,
    choice: Option<AutomaticFetchChoice>,
    question: Option<Box<AutomaticFetchQuestion>>,
}

fn auto_fetch(
    target: &Target,
    remote: String,
    allow: Option<String>,
    by_hand: bool,
    ask: bool,
) -> Result<Output, Failure> {
    let local = target.local()?;
    let common = local.common_directory();
    let store = store::open_peer_sql_store(&data_dir::app_data_dir()?)?;
    let question = if by_hand || ask {
        None
    } else {
        git_engine::automatic_fetch_question(
            local.repository_path()?,
            &remote,
            git_engine::GitEnvironmentPolicy::HonourCaller,
        )?
    };
    if let Some(digest) = &allow
        && question.as_ref().is_none_or(|question| question.digest != *digest)
    {
        return Err(Error::Validation { reason: ALLOW_MISMATCH.to_owned() }.into());
    }
    if by_hand || ask || allow.is_some() {
        let choice = match allow {
            Some(digest) => Some(AutomaticFetchChoice::Allowed { digest }),
            None => by_hand.then_some(AutomaticFetchChoice::ByHand),
        };
        store::set_automatic_fetch_choice(&store, common, &remote, choice)?;
    }
    let choice = store::automatic_fetch_choices(&store, common)?.remove(&remote);
    let report = AutoFetchReport { remote, choice, question };
    let text = auto_fetch_text(&report);
    Output::new(AUTO_FETCH_COMMAND, &report, text)
}

fn auto_fetch_text(report: &AutoFetchReport) -> String {
    let state = match (&report.choice, &report.question) {
        (Some(AutomaticFetchChoice::ByHand), _) => copy::REMOTE_FETCH_BY_HAND,
        (Some(AutomaticFetchChoice::Allowed { digest }), Some(question))
            if *digest == question.digest =>
        {
            copy::REMOTE_FETCH_ALLOWED
        }
        (Some(AutomaticFetchChoice::Allowed { .. }), Some(_)) => copy::REMOTE_FETCH_CHANGED,
        (Some(AutomaticFetchChoice::Allowed { .. }), None) => copy::REMOTE_FETCH_AUTOMATIC,
        (None, Some(_)) => copy::REMOTE_FETCH_WAITS,
        (None, None) => copy::REMOTE_FETCH_DEFAULT,
    };
    let mut lines = vec![state.to_string()];
    if let Some(question) = &report.question {
        lines.push(copy::remote_fetch_address(&question.address));
        if let Some(command) = &question.command {
            lines.push(copy::remote_fetch_command(views::sanitize(command)));
        }
        if let Some(route) = &question.route {
            lines.push(copy::remote_fetch_route(views::sanitize(route)));
        }
        if let Some(agent) = &question.agent {
            lines.push(copy::remote_fetch_agent(views::sanitize(agent)));
        }
        lines.push(copy::remote_fetch_digest(&question.digest));
    }
    format!("{}\n", lines.join("\n"))
}

fn mutation_output(
    command: &'static str,
    operation: &'static str,
    result: &MutationResult,
    outcome: &git_engine::RemoteMutationOutcome,
) -> Result<Output, Failure> {
    if outcome.exit_code != crate::reply::EXIT_SUCCESS {
        return Err(Failure::GitProcess {
            error: Box::new(Error::Git { operation, detail: outcome.stderr.trim().to_owned() }),
            exit_code: outcome.exit_code,
            stdout: outcome.stdout.clone(),
            stderr: outcome.stderr.clone(),
        });
    }
    Ok(Output::new(command, result, outcome.stdout.clone())?.with_stderr(outcome.stderr.clone()))
}

async fn show(target: &Target, name: String) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::RemoteShow { name }).await?;
    expect_read!(&result, RemoteShow(outcome), SHOW_COMMAND);
    if outcome.exit_code != crate::reply::EXIT_SUCCESS {
        return Err(Failure::GitProcess {
            error: Box::new(Error::Git {
                operation: SHOW_OPERATION,
                detail: outcome.stderr.trim().to_owned(),
            }),
            exit_code: outcome.exit_code,
            stdout: outcome.stdout.clone(),
            stderr: outcome.stderr.clone(),
        });
    }
    Ok(Output::new(SHOW_COMMAND, &result, outcome.stdout.clone())?
        .with_stderr(outcome.stderr.clone()))
}

async fn list(target: &Target) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::Remotes {}).await?;
    expect_read!(&result, Remotes(remotes), LIST_COMMAND);
    Output::new(LIST_COMMAND, &result, views::remotes(remotes))
}

pub async fn ls_remote(
    target: &Target,
    remote_name: String,
    pattern: Option<String>,
    token: &TokenArgs,
) -> Result<Output, Failure> {
    let operation = TransportOperation::RemoteRefs { remote_name, pattern };
    let response = target.transport(operation, token).await?;
    let result = &response.result;
    expect_variant!(result, TransportResult::RemoteRefs(refs), LS_REMOTE_COMMAND);
    let text = refs
        .iter()
        .map(|entry| format!("{}\t{}\n", views::sanitize(&entry.oid), views::sanitize(&entry.name)))
        .collect::<String>();
    Ok(Output::new(LS_REMOTE_COMMAND, result, text)?.with_warning(response.warning))
}

async fn tip(
    target: &Target,
    remote_name: String,
    branch: String,
    token: &TokenArgs,
) -> Result<Output, Failure> {
    let operation = TransportOperation::RemoteTip { remote_name, branch_name: branch };
    let response = target.transport(operation, token).await?;
    let result = &response.result;
    expect_variant!(result, TransportResult::RemoteTip(oid), TIP_COMMAND);
    Ok(Output::new(TIP_COMMAND, result, format!("{oid}\n"))?.with_warning(response.warning))
}
