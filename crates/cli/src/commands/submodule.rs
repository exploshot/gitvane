use crate::commands::log::{DEFAULT_LIMIT, parse_limit};
use crate::commands::transport::TokenArgs;
use crate::reply::{Failure, Output, expect_read, expect_variant, result_mismatch};
use crate::target::Target;
use crate::views;
use clap::Subcommand;
use serde::Serialize;
use shared_errors::Error;
use shared_types::{
    LeftBehind, SubmoduleAddRequest, SubmoduleCheckout, SubmoduleHead, SubmoduleListing,
    SubmoduleMetadata, SubmoduleUrlScheme, is_relative_address, resolve_address, resolve_recorded,
};
use std::collections::HashMap;
use std::io::ErrorKind;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};
use workspace_runtime::transport::{TransportOperation, TransportResult};

const LIST_COMMAND: &str = "submodule.list";
const INSPECT_COMMAND: &str = "submodule.inspect";
const UNCHECKED_SUBMODULES: &str = "submodules could not be checked";
const MODULES_FILE: &str = ".gitmodules";
const INIT_COMMAND: &str = "submodule.init";
const SYNC_URL_COMMAND: &str = "submodule.sync";
const ADD_COMMAND: &str = "submodule.add";
const SET_URL_COMMAND: &str = "submodule.set-url";
const UPDATE_COMMAND: &str = "submodule.update";
const LOG_COMMAND: &str = "submodule.log";
const CHECKOUT_COMMAND: &str = "submodule.checkout";
const REMOVE_COMMAND: &str = "submodule.remove";
const INIT_COMPLETE: &str = "Initialized submodule";
const SYNC_URL_COMPLETE: &str = "Synchronized submodule URL";
const ADD_COMPLETE: &str = "Added submodule";
const SET_URL_COMPLETE: &str = "Changed the URL of submodule";
const UPDATE_COMPLETE: &str = "Updated submodule";
const REMOVE_COMPLETE: &str = "Removed submodule";
const CHECKOUT_COMPLETE: &str = "Checked out submodule commit in";
const RESOLVED_ADDRESS: &str = "Resolved address";
const MORE_HISTORY: &str = "More history available; raise --limit.\n";
const HEAD_UNAVAILABLE: &str = "submodule has no checked-out head";
const TOKEN_MCP_UNSUPPORTED: &str = "token flags are unavailable for MCP submodule updates";

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct SubmoduleMutationData {
    path: String,
    outcome: SubmoduleMutationOutcome,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
enum SubmoduleMutationOutcome {
    Initialized,
    UrlSynchronized,
    Added,
    UrlChanged,
    UpdatedToRecordedCommit,
    CommitCheckedOut,
    Removed,
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
enum SubmoduleMutationOperation {
    InitSubmodule,
    SyncSubmoduleUrl,
    AddSubmodule,
    SetSubmoduleUrl,
    UpdateSubmoduleToRecordedCommit,
    CheckoutSubmoduleCommit,
    RemoveSubmodule,
}

#[derive(Clone, Serialize)]
struct SubmoduleMutationReply {
    operation: SubmoduleMutationOperation,
    data: SubmoduleMutationData,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum SubmoduleCommand {
    #[command(about = "List submodules")]
    List,
    #[command(about = "Inspect a submodule")]
    Inspect {
        #[arg(help = "Submodule path", value_parser = crate::parse_text)]
        path: String,
    },
    #[command(about = "Initialize a submodule")]
    Init {
        #[arg(help = "Submodule path", value_parser = crate::parse_text)]
        path: String,
    },
    #[command(about = "Add a submodule; staged, not committed")]
    Add {
        #[arg(help = "Repository address, as for clone", value_parser = crate::parse_text)]
        url: String,
        #[arg(help = "Folder inside the repository", value_parser = crate::parse_text)]
        path: String,
        #[arg(help = "Branch to check out and record", long, short, value_parser = crate::parse_text)]
        branch: Option<String>,
        #[command(flatten)]
        token: TokenArgs,
    },
    #[command(about = "Change the address of a submodule")]
    SetUrl {
        #[arg(help = "Submodule path", value_parser = crate::parse_text)]
        path: String,
        #[arg(help = "Repository address, as for clone", value_parser = crate::parse_text)]
        url: String,
    },
    #[command(about = "Synchronize a submodule URL from .gitmodules")]
    Sync {
        #[arg(help = "Submodule path", value_parser = crate::parse_text)]
        path: String,
    },
    #[command(about = "Update a submodule to its recorded commit")]
    Update {
        #[arg(help = "Submodule path", value_parser = crate::parse_text)]
        path: String,
        #[command(flatten)]
        token: TokenArgs,
    },
    #[command(about = "List a submodule's commit history")]
    Log {
        #[arg(help = "Submodule path", value_parser = crate::parse_text)]
        path: String,
        #[arg(help = "Maximum commits to list", long, value_name = "N", default_value_t = DEFAULT_LIMIT, value_parser = parse_limit)]
        limit: u32,
    },
    #[command(about = "Check out a commit in a submodule")]
    Checkout {
        #[arg(help = "Submodule path", value_parser = crate::parse_text)]
        path: String,
        #[arg(help = "Commit object id", value_parser = crate::parse_text)]
        commit: String,
    },
    #[command(about = "Remove a submodule")]
    Remove {
        #[arg(help = "Submodule path", value_parser = crate::parse_text)]
        path: String,
    },
}

pub async fn listing(target: &Target) -> Result<SubmoduleListing, Failure> {
    if let Target::Local(local) = target
        && let Err(error) = local.path().join(MODULES_FILE).symlink_metadata()
        && error.kind() == ErrorKind::NotFound
    {
        return Ok(SubmoduleListing::default());
    }
    let result = target.read(ReadOperation::Submodules {}).await?;
    expect_read!(result, Submodules(listing), LIST_COMMAND);
    Ok(listing)
}

async fn left_behind(earlier: &SubmoduleListing, target: &Target) -> Result<Vec<String>, Failure> {
    let mut lines = Vec::new();
    for (path, before) in listing(target).await?.repinned(earlier) {
        let submodule_path = path.clone();
        let result = target.read(ReadOperation::SubmoduleInspection { submodule_path }).await?;
        expect_read!(result, SubmoduleInspection(inspection), INSPECT_COMMAND);
        lines.extend(inspection.checkout.left_behind(before.as_deref()).map(|left| match left {
            LeftBehind::Updatable => format!(
                "submodule {path} stayed at its earlier commit; run `gv submodule update {path}`"
            ),
            LeftBehind::LeftAlone => {
                format!("submodule {path} is not at the recorded commit and is left as it is")
            }
        }));
    }
    Ok(lines)
}

pub async fn note_left_behind(
    output: Output,
    earlier: Result<SubmoduleListing, Failure>,
    target: &Target,
) -> Output {
    let lines = match earlier {
        Ok(earlier) => left_behind(&earlier, target).await,
        Err(failure) => Err(failure),
    };
    let note = match lines {
        Ok(lines) if lines.is_empty() => return output,
        Ok(lines) => lines.join("\n"),
        Err(failure) => format!("{UNCHECKED_SUBMODULES}: {}", failure.message()),
    };
    let warning = match output.warning() {
        Some(first) => format!("{first}\n{note}"),
        None => note,
    };
    output.with_warning(Some(warning))
}

pub async fn run(command: SubmoduleCommand, target: &Target, mcp: bool) -> Result<Output, Failure> {
    match command {
        SubmoduleCommand::List => {
            let result = target.read(ReadOperation::Submodules {}).await?;
            expect_read!(&result, Submodules(listing), LIST_COMMAND);
            Output::new(LIST_COMMAND, &result, views::submodules(listing))
        }
        SubmoduleCommand::Inspect { path } => {
            let submodule_path = target.subproject_path_argument(&path)?;
            let result = target.read(ReadOperation::SubmoduleInspection { submodule_path }).await?;
            expect_read!(&result, SubmoduleInspection(inspection), INSPECT_COMMAND);
            Output::new(INSPECT_COMMAND, &result, views::submodule_inspect(inspection))
        }
        SubmoduleCommand::Init { path } => {
            mutate(target, path, INIT_COMMAND, INIT_COMPLETE, mcp, |submodule_path| {
                MutationOperation::InitSubmodule { submodule_path }
            })
            .await
        }
        SubmoduleCommand::Add { url, path, branch, token } => {
            add(target, url, path, branch, &token).await
        }
        SubmoduleCommand::SetUrl { path, url } => {
            let resolved_url = announce_resolved(target, &url, SET_URL_COMMAND).await?;
            mutate(target, path, SET_URL_COMMAND, SET_URL_COMPLETE, mcp, |submodule_path| {
                MutationOperation::SetSubmoduleUrl { submodule_path, url, resolved_url }
            })
            .await
        }
        SubmoduleCommand::Sync { path } => {
            announce_recorded(target, &path, SYNC_URL_COMMAND).await?;
            mutate(target, path, SYNC_URL_COMMAND, SYNC_URL_COMPLETE, mcp, |submodule_path| {
                MutationOperation::SyncSubmoduleUrl { submodule_path }
            })
            .await
        }
        SubmoduleCommand::Update { path, token } => {
            announce_recorded(target, &path, UPDATE_COMMAND).await?;
            if mcp {
                if token.selected() {
                    return Err(
                        Error::Validation { reason: TOKEN_MCP_UNSUPPORTED.to_owned() }.into()
                    );
                }
                mutate(target, path, UPDATE_COMMAND, UPDATE_COMPLETE, mcp, |submodule_path| {
                    MutationOperation::UpdateSubmoduleToRecordedCommit { submodule_path }
                })
                .await
            } else {
                update(target, path, &token).await
            }
        }
        SubmoduleCommand::Log { path, limit } => {
            let submodule_path = target.subproject_path_argument(&path)?;
            let inspected = target
                .read(ReadOperation::SubmoduleInspection { submodule_path: submodule_path.clone() })
                .await?;
            expect_read!(&inspected, SubmoduleInspection(inspection), LOG_COMMAND);
            let SubmoduleCheckout::Available {
                head:
                    SubmoduleHead::Detached { oid: head } | SubmoduleHead::Branch { oid: head, .. },
                ..
            } = &inspection.checkout
            else {
                return Err(Error::Validation { reason: HEAD_UNAVAILABLE.to_owned() }.into());
            };
            let operation =
                ReadOperation::SubmoduleHistory { submodule_path, head: head.clone(), limit };
            let result = target.read(operation).await?;
            expect_variant!(&result, ReadResult::LogPage { page, .. }, LOG_COMMAND);
            let mut text = views::log(page, &HashMap::new(), false);
            if page.has_more || page.truncation.is_some() {
                text.push_str(MORE_HISTORY);
            }
            Output::new(LOG_COMMAND, &result, text)
        }
        SubmoduleCommand::Checkout { path, commit } => {
            mutate(target, path, CHECKOUT_COMMAND, CHECKOUT_COMPLETE, mcp, |submodule_path| {
                MutationOperation::CheckoutSubmoduleCommit { submodule_path, commit_oid: commit }
            })
            .await
        }
        SubmoduleCommand::Remove { path } => {
            mutate(target, path, REMOVE_COMMAND, REMOVE_COMPLETE, mcp, |submodule_path| {
                MutationOperation::RemoveSubmodule { submodule_path }
            })
            .await
        }
    }
}

async fn update(target: &Target, path: String, token: &TokenArgs) -> Result<Output, Failure> {
    let submodule_path = target.subproject_path_argument(&path)?;
    let response = target
        .transport(
            TransportOperation::UpdateSubmodule { submodule_path: submodule_path.clone() },
            token,
        )
        .await?;
    expect_variant!(response.result, TransportResult::UpdateSubmodule(()), UPDATE_COMMAND);
    transported(
        UPDATE_COMMAND,
        UPDATE_COMPLETE,
        SubmoduleMutationOperation::UpdateSubmoduleToRecordedCommit,
        SubmoduleMutationOutcome::UpdatedToRecordedCommit,
        submodule_path,
        response.warning,
    )
}

async fn addressed_listing(
    target: &Target,
    command: &'static str,
) -> Result<SubmoduleListing, Failure> {
    let result = target.read(ReadOperation::Submodules {}).await?;
    expect_read!(&result, Submodules(listing), command);
    Ok(listing.clone())
}

fn announce(resolved: &str) {
    eprintln!("{RESOLVED_ADDRESS}: {}", crate::output::terminal_safe_field(resolved));
}

async fn announce_resolved(
    target: &Target,
    written: &str,
    command: &'static str,
) -> Result<Option<String>, Failure> {
    if !is_relative_address(written) {
        return Ok(None);
    }
    let Some(base) = addressed_listing(target, command).await?.address_base else {
        return Ok(None);
    };
    let resolved = String::from(resolve_address(Some(&base), written)?);
    announce(&resolved);
    Ok(Some(resolved))
}

async fn announce_recorded(
    target: &Target,
    path: &str,
    command: &'static str,
) -> Result<(), Failure> {
    let submodule_path = target.subproject_path_argument(path)?;
    let listing = addressed_listing(target, command).await?;
    let recorded = listing.entries.iter().find(|entry| entry.path == submodule_path);
    if let Some(base) = &listing.address_base
        && let Some(SubmoduleMetadata::Configured { url: Some(url), .. }) =
            recorded.map(|entry| &entry.metadata)
        && url.scheme == SubmoduleUrlScheme::Relative
    {
        announce(&resolve_recorded(Some(base), &url.display)?);
    }
    Ok(())
}

async fn add(
    target: &Target,
    url: String,
    path: String,
    branch: Option<String>,
    token: &TokenArgs,
) -> Result<Output, Failure> {
    let path = target.subproject_path_argument(&path)?;
    let resolved_url = announce_resolved(target, &url, ADD_COMMAND).await?;
    let request = SubmoduleAddRequest { url, path: path.clone(), branch, resolved_url };
    let response = target.transport(TransportOperation::AddSubmodule { request }, token).await?;
    expect_variant!(response.result, TransportResult::AddSubmodule(()), ADD_COMMAND);
    transported(
        ADD_COMMAND,
        ADD_COMPLETE,
        SubmoduleMutationOperation::AddSubmodule,
        SubmoduleMutationOutcome::Added,
        path,
        response.warning,
    )
}

fn transported(
    command: &'static str,
    complete: &'static str,
    operation: SubmoduleMutationOperation,
    outcome: SubmoduleMutationOutcome,
    path: String,
    warning: Option<String>,
) -> Result<Output, Failure> {
    let human = format!("{complete} {}\n", views::sanitize(&path));
    let reply = SubmoduleMutationReply { operation, data: SubmoduleMutationData { path, outcome } };
    Ok(Output::new(command, &reply, human)?.with_warning(warning))
}

async fn mutate(
    target: &Target,
    path: String,
    command: &'static str,
    complete: &'static str,
    mcp: bool,
    operation: impl FnOnce(String) -> MutationOperation,
) -> Result<Output, Failure> {
    let submodule_path = target.subproject_path_argument(&path)?;
    let result = if mcp && command == UPDATE_COMMAND {
        target.update_mcp_submodule(submodule_path.clone()).await?
    } else {
        target.mutate(operation(submodule_path.clone())).await?
    };
    let (operation, outcome) = match (&result, command) {
        (MutationResult::InitSubmodule(_), INIT_COMMAND) => {
            (SubmoduleMutationOperation::InitSubmodule, SubmoduleMutationOutcome::Initialized)
        }
        (MutationResult::SyncSubmoduleUrl(_), SYNC_URL_COMMAND) => (
            SubmoduleMutationOperation::SyncSubmoduleUrl,
            SubmoduleMutationOutcome::UrlSynchronized,
        ),
        (MutationResult::SetSubmoduleUrl(_), SET_URL_COMMAND) => {
            (SubmoduleMutationOperation::SetSubmoduleUrl, SubmoduleMutationOutcome::UrlChanged)
        }
        (MutationResult::UpdateSubmoduleToRecordedCommit(_), UPDATE_COMMAND) => (
            SubmoduleMutationOperation::UpdateSubmoduleToRecordedCommit,
            SubmoduleMutationOutcome::UpdatedToRecordedCommit,
        ),
        (MutationResult::CheckoutSubmoduleCommit(_), CHECKOUT_COMMAND) => (
            SubmoduleMutationOperation::CheckoutSubmoduleCommit,
            SubmoduleMutationOutcome::CommitCheckedOut,
        ),
        (MutationResult::RemoveSubmodule(_), REMOVE_COMMAND) => {
            (SubmoduleMutationOperation::RemoveSubmodule, SubmoduleMutationOutcome::Removed)
        }
        _ => return Err(result_mismatch(command)),
    };
    let human = format!("{complete} {}\n", views::sanitize(&submodule_path));
    let reply = SubmoduleMutationReply {
        operation,
        data: SubmoduleMutationData { path: submodule_path, outcome },
    };
    Output::new(command, &reply, human)
}
