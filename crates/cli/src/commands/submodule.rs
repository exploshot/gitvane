use crate::commands::log::{DEFAULT_LIMIT, parse_limit};
use crate::commands::transport::TokenArgs;
use crate::copy;
use crate::reply::{
    Failure, Output, expect_mutation, expect_read, expect_variant, result_mismatch,
};
use crate::target::Target;
use crate::views;
use clap::{ArgGroup, Args, Subcommand};
use serde::Serialize;
use shared_errors::Error;
use shared_types::{
    LeftBehind, SubmoduleAddRequest, SubmoduleListing, SubmoduleMetadata, SubmodulePresence,
    SubmoduleUrlScheme, is_relative_address, resolve_address, resolve_recorded,
};
use std::collections::{BTreeMap, HashMap};
use std::io::ErrorKind;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};
use workspace_runtime::transport::{TransportOperation, TransportResult};

const LIST_COMMAND: &str = "submodule.list";
const INSPECT_COMMAND: &str = "submodule.inspect";
const MODULES_FILE: &str = ".gitmodules";
const INIT_COMMAND: &str = "submodule.init";
const SYNC_URL_COMMAND: &str = "submodule.sync";
const ADD_COMMAND: &str = "submodule.add";
const SET_URL_COMMAND: &str = "submodule.set-url";
const UPDATE_COMMAND: &str = "submodule.update";
const LOG_COMMAND: &str = "submodule.log";
const CHECKOUT_COMMAND: &str = "submodule.checkout";
const REMOVE_COMMAND: &str = "submodule.remove";
const CHECKED_OUT_FIELD: &str = "checkedOut";
const LISTING_TRUNCATED: &str = "the submodule list is cut off; update them by path";
const UPDATE_PATH_HELP: &str = "Submodule path; every submodule without it";
const UPDATE_INIT_HELP: &str = "Initialize before updating";
const INIT_ARGUMENT: &str = "init";
const UPDATE_TARGET_GROUP: &str = "submodule_update_target";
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
    Skipped,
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

#[derive(Clone, Serialize)]
struct SubmodulesUpdatedReply {
    operation: SubmoduleMutationOperation,
    data: Vec<SubmoduleMutationData>,
}

#[derive(Debug, Args, PartialEq, Eq)]
#[command(group(ArgGroup::new(UPDATE_TARGET_GROUP).required(true).multiple(true).args(["path", INIT_ARGUMENT])))]
pub struct SubmoduleUpdateArgs {
    #[arg(help = UPDATE_PATH_HELP, value_parser = crate::parse_text)]
    pub path: Option<String>,
    #[arg(long, help = UPDATE_INIT_HELP)]
    pub init: bool,
    #[command(flatten)]
    pub token: TokenArgs,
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
        #[command(flatten)]
        args: SubmoduleUpdateArgs,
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
            LeftBehind::Updatable => copy::submodule_behind(&path),
            LeftBehind::LeftAlone => copy::submodule_left_alone(&path),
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
        Err(failure) => copy::submodule_unchecked(failure.message()),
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
            list(target, &result, listing).await
        }
        SubmoduleCommand::Inspect { path } => {
            let submodule_path = target.subproject_path_argument(&path)?;
            let result = target.read(ReadOperation::SubmoduleInspection { submodule_path }).await?;
            expect_read!(&result, SubmoduleInspection(inspection), INSPECT_COMMAND);
            Output::new(INSPECT_COMMAND, &result, views::submodule_inspect(inspection))
        }
        SubmoduleCommand::Init { path } => {
            mutate(target, path, INIT_COMMAND, copy::submodule_initialized, |submodule_path| {
                MutationOperation::InitSubmodule { submodule_path }
            })
            .await
        }
        SubmoduleCommand::Add { url, path, branch, token } => {
            add(target, url, path, branch, &token).await
        }
        SubmoduleCommand::SetUrl { path, url } => {
            let resolved_url = announce_resolved(target, &url, SET_URL_COMMAND).await?;
            mutate(target, path, SET_URL_COMMAND, copy::submodule_url_changed, |submodule_path| {
                MutationOperation::SetSubmoduleUrl { submodule_path, url, resolved_url }
            })
            .await
        }
        SubmoduleCommand::Sync { path } => {
            let recorded = target.subproject_path_argument(&path)?;
            announce_recorded(target, &recorded, SYNC_URL_COMMAND).await?;
            mutate(target, path, SYNC_URL_COMMAND, copy::submodule_synchronized, |submodule_path| {
                MutationOperation::SyncSubmoduleUrl { submodule_path }
            })
            .await
        }
        SubmoduleCommand::Update { args } => update(target, args, mcp).await,
        SubmoduleCommand::Log { path, limit } => {
            let submodule_path = target.subproject_path_argument(&path)?;
            let inspected = target
                .read(ReadOperation::SubmoduleInspection { submodule_path: submodule_path.clone() })
                .await?;
            expect_read!(&inspected, SubmoduleInspection(inspection), LOG_COMMAND);
            let Some(head) = inspection.checkout.head_oid() else {
                return Err(Error::Validation { reason: HEAD_UNAVAILABLE.to_owned() }.into());
            };
            let operation =
                ReadOperation::SubmoduleHistory { submodule_path, head: head.to_owned(), limit };
            let result = target.read(operation).await?;
            expect_variant!(&result, ReadResult::LogPage { page, .. }, LOG_COMMAND);
            let mut text = views::log(page, &HashMap::new(), false);
            if page.has_more || page.truncation.is_some() {
                text.push_str(&format!("{}\n", copy::SUBMODULE_MORE_HISTORY));
            }
            Output::new(LOG_COMMAND, &result, text)
        }
        SubmoduleCommand::Checkout { path, commit } => {
            mutate(target, path, CHECKOUT_COMMAND, copy::submodule_checked_out, |submodule_path| {
                MutationOperation::CheckoutSubmoduleCommit { submodule_path, commit_oid: commit }
            })
            .await
        }
        SubmoduleCommand::Remove { path } => {
            mutate(target, path, REMOVE_COMMAND, copy::submodule_removed, |submodule_path| {
                MutationOperation::RemoveSubmodule { submodule_path }
            })
            .await
        }
    }
}

async fn list(
    target: &Target,
    result: &ReadResult,
    listing: &SubmoduleListing,
) -> Result<Output, Failure> {
    let mut checked_out = BTreeMap::new();
    for entry in &listing.entries {
        if entry.presence != SubmodulePresence::Present {
            continue;
        }
        let submodule_path = entry.path.clone();
        let inspected = target.read(ReadOperation::SubmoduleInspection { submodule_path }).await?;
        expect_read!(&inspected, SubmoduleInspection(inspection), LIST_COMMAND);
        if let Some(oid) = inspection.checkout.head_oid() {
            checked_out.insert(entry.path.clone(), oid.to_owned());
        }
    }
    let text = views::submodules(listing, &checked_out);
    let mut output = Output::new(LIST_COMMAND, result, text)?;
    let Some(listed) = output.result["data"]["entries"].as_array_mut() else {
        return Err(result_mismatch(LIST_COMMAND));
    };
    for (value, entry) in listed.iter_mut().zip(&listing.entries) {
        value[CHECKED_OUT_FIELD] = checked_out.get(&entry.path).cloned().into();
    }
    Ok(output)
}

async fn update(target: &Target, args: SubmoduleUpdateArgs, mcp: bool) -> Result<Output, Failure> {
    let SubmoduleUpdateArgs { path, init, token } = args;
    if mcp && token.selected() {
        return Err(Error::Validation { reason: TOKEN_MCP_UNSUPPORTED.to_owned() }.into());
    }
    if let Some(path) = path {
        let submodule_path = target.subproject_path_argument(&path)?;
        let disabled = match target {
            Target::Local(local) => {
                let repository = local.repository_path()?;
                git_engine::submodule_update_disabled(repository, &submodule_path)?
            }
            Target::Remote(_) => {
                let read =
                    ReadOperation::SubmoduleInspection { submodule_path: submodule_path.clone() };
                let result = target.read(read).await?;
                expect_read!(result, SubmoduleInspection(inspection), UPDATE_COMMAND);
                inspection.update_disabled
            }
        };
        if disabled {
            if init {
                initialize(target, &submodule_path).await?;
            }
            return transported(
                UPDATE_COMMAND,
                copy::submodule_skipped,
                SubmoduleMutationOperation::UpdateSubmoduleToRecordedCommit,
                SubmoduleMutationOutcome::Skipped,
                submodule_path,
                None,
            );
        }
        let warning = update_one(target, &submodule_path, init, &token, mcp).await?;
        return transported(
            UPDATE_COMMAND,
            copy::submodule_updated,
            SubmoduleMutationOperation::UpdateSubmoduleToRecordedCommit,
            SubmoduleMutationOutcome::UpdatedToRecordedCommit,
            submodule_path,
            warning,
        );
    }
    let listing = addressed_listing(target, UPDATE_COMMAND).await?;
    if listing.truncation.is_some() {
        return Err(Error::Validation { reason: LISTING_TRUNCATED.to_owned() }.into());
    }
    let mut data = Vec::new();
    let mut human = String::new();
    let mut warnings = Vec::new();
    let repository = target.local()?.repository_path()?;
    for path in git_engine::submodules_to_update(repository, &listing)? {
        warnings.extend(update_one(target, &path, init, &token, mcp).await?);
        human.push_str(&format!("{}\n", copy::submodule_updated(views::sanitize(&path))));
        let outcome = SubmoduleMutationOutcome::UpdatedToRecordedCommit;
        data.push(SubmoduleMutationData { path, outcome });
    }
    let operation = SubmoduleMutationOperation::UpdateSubmoduleToRecordedCommit;
    let reply = SubmodulesUpdatedReply { operation, data };
    let warning = (!warnings.is_empty()).then(|| warnings.join("\n"));
    Ok(Output::new(UPDATE_COMMAND, &reply, human)?.with_warning(warning))
}

async fn initialize(target: &Target, submodule_path: &str) -> Result<(), Failure> {
    let submodule_path = submodule_path.to_owned();
    let result = target.mutate(MutationOperation::InitSubmodule { submodule_path }).await?;
    expect_mutation!(result, InitSubmodule(_), INIT_COMMAND);
    Ok(())
}

async fn update_one(
    target: &Target,
    submodule_path: &str,
    init: bool,
    token: &TokenArgs,
    mcp: bool,
) -> Result<Option<String>, Failure> {
    let submodule_path = submodule_path.to_owned();
    if init {
        initialize(target, &submodule_path).await?;
    }
    announce_recorded(target, &submodule_path, UPDATE_COMMAND).await?;
    if mcp {
        let result = target.update_mcp_submodule(submodule_path).await?;
        expect_mutation!(result, UpdateSubmoduleToRecordedCommit(_), UPDATE_COMMAND);
        return Ok(None);
    }
    let operation = TransportOperation::UpdateSubmodule { submodule_path };
    let response = target.transport(operation, token).await?;
    expect_variant!(response.result, TransportResult::UpdateSubmodule(()), UPDATE_COMMAND);
    Ok(response.warning)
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
    let address = crate::output::terminal_safe_field(resolved);
    eprintln!("{}", copy::submodule_resolved_address(address));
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
    submodule_path: &str,
    command: &'static str,
) -> Result<(), Failure> {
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
        copy::submodule_added,
        SubmoduleMutationOperation::AddSubmodule,
        SubmoduleMutationOutcome::Added,
        path,
        response.warning,
    )
}

type Completed = fn(String) -> String;

fn transported(
    command: &'static str,
    complete: Completed,
    operation: SubmoduleMutationOperation,
    outcome: SubmoduleMutationOutcome,
    path: String,
    warning: Option<String>,
) -> Result<Output, Failure> {
    let human = format!("{}\n", complete(views::sanitize(&path)));
    let reply = SubmoduleMutationReply { operation, data: SubmoduleMutationData { path, outcome } };
    Ok(Output::new(command, &reply, human)?.with_warning(warning))
}

async fn mutate(
    target: &Target,
    path: String,
    command: &'static str,
    complete: Completed,
    operation: impl FnOnce(String) -> MutationOperation,
) -> Result<Output, Failure> {
    let submodule_path = target.subproject_path_argument(&path)?;
    let result = target.mutate(operation(submodule_path.clone())).await?;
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
        (MutationResult::CheckoutSubmoduleCommit(_), CHECKOUT_COMMAND) => (
            SubmoduleMutationOperation::CheckoutSubmoduleCommit,
            SubmoduleMutationOutcome::CommitCheckedOut,
        ),
        (MutationResult::RemoveSubmodule(_), REMOVE_COMMAND) => {
            (SubmoduleMutationOperation::RemoveSubmodule, SubmoduleMutationOutcome::Removed)
        }
        _ => return Err(result_mismatch(command)),
    };
    let human = format!("{}\n", complete(views::sanitize(&submodule_path)));
    let reply = SubmoduleMutationReply {
        operation,
        data: SubmoduleMutationData { path: submodule_path, outcome },
    };
    Output::new(command, &reply, human)
}
