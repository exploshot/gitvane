use std::collections::BTreeMap;
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::sync::Arc;

use clap::{Args, Subcommand};
use gitvane_core::gitvane_account::GitVaneAccountRelay;
use gitvane_core::space_service::{
    CodeSharing, ConflictedDocument, SpaceAccountName, SpaceService,
};
use rustix::termios::{LocalModes, OptionalActions, tcgetattr, tcsetattr};
use serde::Serialize;
use shared_errors::{Error, RelaySpaceError};
use shared_types::{SpaceDevice, SpaceStatus};
use team_docs::{AdmissionCode, DeviceId, RecoveryKey, Seat, SpaceId, Zeroizing, refuse};
use workspace_runtime::agent_run_launch::cli_search_paths_without_shell;
use workspace_runtime::space_admin::Removal;

use crate::GlobalArgs;
use crate::copy;
use crate::data_dir;
use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::views::space as view;

const LIST_COMMAND: &str = "space.list";
const CREATE_COMMAND: &str = "space.create";
const DEVICE_CODE_COMMAND: &str = "space.device-code";
const ADMIT_COMMAND: &str = "space.admit";
const JOIN_COMMAND: &str = "space.join";
const MEMBERS_COMMAND: &str = "space.members";
const REMOVE_COMMAND: &str = "space.remove";
const RECOVERY_CODE_COMMAND: &str = "space.recovery-code";
const RECOVER_COMMAND: &str = "space.recover";
const LINK_COMMAND: &str = "space.link";
const UNLINK_COMMAND: &str = "space.unlink";
const SYNC_COMMAND: &str = "space.sync";
const DELETE_COMMAND: &str = "space.delete";
const TAKE_VERSION_COMMAND: &str = "space.take-version";
const DROP_TRUST_COMMAND: &str = "space.drop-trust";
const CODE_INDEX_COMMAND: &str = "space.code-index";
const SHARING_ON: &str = "on";
const SHARING_OFF: &str = "off";
const UNKNOWN_SPACE: &str = "this device has no space with this ID; gv space list shows them";
const SPACE_HELP: &str = "Space ID as 32 hex characters";
const DEVICE_HELP: &str = "Device ID as 64 hex characters";
const LABEL_HELP: &str = "Name of this device that the other members see";
const FINGERPRINT_HELP: &str = "Expected fingerprint; replaces the question whether it matches";
const YES_HELP: &str = "Confirm without a prompt";
const PROMPT_OPERATION: &str = "space_prompt";
const CONFIRM_REQUIRED: &str = "this command asks for a confirmation and needs a terminal";
const CONFIRM_REFUSED: &str = "space command was not confirmed";
const INPUT_MAX_BYTES: usize = 4096;
const INPUT_TOO_LONG: &str = "input exceeds its size limit";
const INPUT_NOT_UTF8: &str = "input is not valid UTF-8";
const CODE_MISSING: &str = "expected a code on standard input";
const FINGERPRINT_MISMATCH: &str = "the fingerprint differs from the expected one";
const REPLACE_REQUIRED: &str = "this device already has the space; pass --replace to confirm";
const RECOVERY_TERMINAL: &str = "a recovery code is only shown on a terminal";
const RECOVERY_CHOICE: &str = "a recovery code is only shown on a terminal; pass --no-recovery to create the space without it";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum SpaceCommand {
    #[command(about = "List the encrypted spaces of this device")]
    List {
        #[arg(long, help = "List the spaces of the GitVane account at the relay")]
        account: bool,
    },
    #[command(about = "Create an encrypted space and its recovery code")]
    Create {
        #[arg(long, value_parser = crate::parse_text, help = LABEL_HELP)]
        label: String,
        #[arg(
            long,
            conflicts_with = "save_vault",
            help = "Create the space without a recovery code"
        )]
        no_recovery: bool,
        #[command(flatten)]
        save: SaveArgs,
    },
    #[command(about = "Print the code that lets a member admit this device")]
    DeviceCode {
        #[arg(long, value_parser = crate::parse_text, help = LABEL_HELP)]
        label: String,
    },
    #[command(
        about = "Admit a device by its code from standard input and print the admission code"
    )]
    Admit {
        #[arg(value_parser = SpaceId::from_hex, help = SPACE_HELP)]
        space: SpaceId,
        #[command(flatten)]
        seat: SeatArgs,
        #[arg(long, value_parser = crate::parse_text, help = FINGERPRINT_HELP)]
        fingerprint: Option<String>,
    },
    #[command(about = "Join a space with the admission code from standard input")]
    Join {
        #[arg(long, value_parser = crate::parse_text, help = FINGERPRINT_HELP)]
        fingerprint: Option<String>,
        #[arg(long, help = "Replace the state this device already has of the space")]
        replace: bool,
    },
    #[command(about = "List the devices of a space")]
    Members {
        #[arg(value_parser = SpaceId::from_hex, help = SPACE_HELP)]
        space: SpaceId,
        #[arg(long, help = "Ask the relay for the accounts of the devices")]
        accounts: bool,
    },
    #[command(
        about = "Take the space's version of a conflicting document; your copy is kept in a file"
    )]
    TakeVersion {
        #[arg(value_parser = SpaceId::from_hex, help = SPACE_HELP)]
        space: SpaceId,
        #[arg(value_parser = crate::parse_text, help = "Document name shown by gv space members")]
        document: String,
        #[arg(long, help = YES_HELP)]
        yes: bool,
    },
    #[command(about = "Drop the manual trust in a device that was removed from a space")]
    DropTrust {
        #[arg(value_parser = SpaceId::from_hex, help = SPACE_HELP)]
        space: SpaceId,
        #[arg(value_parser = DeviceId::from_hex, help = DEVICE_HELP)]
        device: DeviceId,
    },
    #[command(about = "Remove a device or a whole member from a space")]
    Remove {
        #[arg(value_parser = SpaceId::from_hex, help = SPACE_HELP)]
        space: SpaceId,
        #[arg(value_parser = DeviceId::from_hex, help = DEVICE_HELP)]
        device: DeviceId,
        #[arg(long, help = "Remove every device of the member this device belongs to")]
        member: bool,
        #[arg(long, help = YES_HELP)]
        yes: bool,
    },
    #[command(about = "Create a recovery code that replaces the current one")]
    RecoveryCode {
        #[arg(value_parser = SpaceId::from_hex, help = SPACE_HELP)]
        space: SpaceId,
        #[command(flatten)]
        save: SaveArgs,
    },
    #[command(about = "Open a space with its recovery code from standard input")]
    Recover {
        #[arg(value_parser = SpaceId::from_hex, help = SPACE_HELP)]
        space: SpaceId,
        #[arg(long, value_parser = crate::parse_text, help = LABEL_HELP)]
        label: String,
        #[command(flatten)]
        save: SaveArgs,
    },
    #[command(
        about = "Share the reviews, programmes and notes on code of this repository with a space"
    )]
    Link {
        #[arg(value_parser = SpaceId::from_hex, help = SPACE_HELP)]
        space: SpaceId,
        #[arg(long, value_parser = SpaceId::from_hex, help = "Space the repository was linked to before")]
        moves_from: Option<SpaceId>,
        #[arg(long, help = YES_HELP)]
        yes: bool,
    },
    #[command(about = "Stop sharing the reviews and programmes of this repository with its space")]
    Unlink {
        #[arg(long, help = "Also allow publishing the reviews through Git again")]
        allow_git: bool,
        #[arg(long, requires = "allow_git", help = YES_HELP)]
        yes: bool,
    },
    #[command(about = "Finish an interrupted change, then pull and publish the reviews of a space")]
    Sync {
        #[arg(value_parser = SpaceId::from_hex, help = SPACE_HELP)]
        space: SpaceId,
        #[arg(long, help = "Mark the reported changes of the device list as seen")]
        acknowledge: bool,
    },
    #[command(
        about = "Show or switch whether a space shares the code index of linked repositories; off by default"
    )]
    CodeIndex {
        #[arg(value_parser = SpaceId::from_hex, help = SPACE_HELP)]
        space: SpaceId,
        #[arg(value_parser = [SHARING_ON, SHARING_OFF], help = "New state; without it the state is shown")]
        state: Option<String>,
    },
    #[command(about = "Delete an own space for all members, or leave the space of someone else")]
    Delete {
        #[arg(value_parser = SpaceId::from_hex, help = SPACE_HELP)]
        space: SpaceId,
        #[arg(long, help = YES_HELP)]
        yes: bool,
    },
}

#[derive(Debug, Clone, Copy, Args, PartialEq, Eq)]
#[group(required = true, multiple = false)]
pub struct SeatArgs {
    #[arg(long, help = "The device is mine and may admit and remove devices")]
    as_admin: bool,
    #[arg(long, help = "The device belongs to a new member")]
    new_member: bool,
    #[arg(long, value_parser = DeviceId::from_hex, help = "The device belongs to the member of this device")]
    same_member_as: Option<DeviceId>,
}

#[derive(Debug, Clone, Args, PartialEq, Eq)]
pub struct SaveArgs {
    #[arg(long, value_name = "VAULT", value_parser = crate::parse_text, help = "Also save the recovery code to this 1Password vault, by name or ID")]
    save_vault: Option<String>,
    #[arg(long, value_name = "ACCOUNT", requires = "save_vault", value_parser = crate::parse_text, help = "1Password account of the vault, by email, address or ID")]
    save_account: Option<String>,
}

impl From<SeatArgs> for Seat {
    fn from(seat: SeatArgs) -> Self {
        match seat.same_member_as {
            Some(device) => Self::SameMemberAs(device),
            None if seat.as_admin => Self::Owner,
            None => Self::NewMember,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemberListing {
    #[serde(flatten)]
    pub status: SpaceStatus,
    pub conflicts: Vec<ConflictedDocument>,
    pub removed_trusted: Vec<SpaceDevice>,
    pub accounts: BTreeMap<String, SpaceAccountName>,
}

fn invalid(reason: &str) -> Failure {
    Error::Validation { reason: reason.to_owned() }.into()
}

fn prompt_failure(error: io::Error) -> Failure {
    Error::Repo { operation: PROMPT_OPERATION, path: None, detail: error.to_string() }.into()
}

fn on_terminal() -> bool {
    io::stdin().is_terminal() && io::stderr().is_terminal()
}

fn tell(text: &str) -> Result<(), Failure> {
    let mut stderr = io::stderr().lock();
    stderr.write_all(text.as_bytes()).and_then(|()| stderr.flush()).map_err(prompt_failure)
}

fn read_line() -> Result<Zeroizing<String>, Failure> {
    let mut line = Zeroizing::new(Vec::with_capacity(INPUT_MAX_BYTES + 1));
    io::stdin()
        .lock()
        .take((INPUT_MAX_BYTES + 1) as u64)
        .read_until(b'\n', &mut line)
        .map_err(prompt_failure)?;
    if line.len() > INPUT_MAX_BYTES {
        return Err(invalid(INPUT_TOO_LONG));
    }
    let text = std::str::from_utf8(&line).map_err(|_| invalid(INPUT_NOT_UTF8))?;
    Ok(Zeroizing::new(text.trim().to_owned()))
}

fn read_code(prompt: &str) -> Result<Zeroizing<String>, Failure> {
    if on_terminal() {
        tell(prompt)?;
    }
    let code = read_line()?;
    if code.is_empty() { Err(invalid(CODE_MISSING)) } else { Ok(code) }
}

fn read_hidden_code(prompt: &str) -> Result<Zeroizing<String>, Failure> {
    let shown = tcgetattr(io::stdin()).map_err(|error| prompt_failure(error.into()))?;
    let mut hidden = shown.clone();
    hidden.local_modes.remove(LocalModes::ECHO);
    hidden.local_modes.insert(LocalModes::ECHONL);
    tcsetattr(io::stdin(), OptionalActions::Flush, &hidden)
        .map_err(|error| prompt_failure(error.into()))?;
    let code = read_code(prompt);
    tcsetattr(io::stdin(), OptionalActions::Now, &shown)
        .map_err(|error| prompt_failure(error.into()))?;
    code
}

async fn stores_recovery_code(
    service: &SpaceService,
    space: SpaceId,
    key: &RecoveryKey,
    save: SaveArgs,
) -> Result<bool, Failure> {
    let code = key.to_code();
    tell(&format!("{}\n\n", copy::SPACE_RECOVERY_CODE_TITLE))?;
    tell(&code)?;
    if let Some(vault) = save.save_vault {
        tell(&format!("\n{}\n", copy::SPACE_SAVING_CODE))?;
        let directories = cli_search_paths_without_shell();
        match service.save_recovery_code(space, code, directories, save.save_account, vault).await {
            Ok(saved) => {
                tell(&view::code_saved(saved.not_remembered.as_ref()))?;
                return Ok(true);
            }
            Err(error) => tell(&view::code_not_saved(&error))?,
        }
    }
    accepts(&view::recovery_code_notice())
}

fn accepts(text: &str) -> Result<bool, Failure> {
    if !on_terminal() {
        return Err(invalid(CONFIRM_REQUIRED));
    }
    tell(text)?;
    tell(&format!("{} ", copy::ASK_CONTINUE))?;
    let answer = read_line()?;
    Ok(answer.eq_ignore_ascii_case("y") || answer.eq_ignore_ascii_case("yes"))
}

fn confirm(text: &str, yes: bool) -> Result<(), Failure> {
    if yes {
        return tell(text);
    }
    if accepts(text)? { Ok(()) } else { Err(invalid(CONFIRM_REFUSED)) }
}

fn confirm_device(text: &str, device: DeviceId, expected: Option<&String>) -> Result<(), Failure> {
    match expected {
        Some(expected) if *expected != device.fingerprint() => Err(invalid(FINGERPRINT_MISMATCH)),
        Some(_) => tell(text),
        None => confirm(text, false),
    }
}

fn with_warning(failure: Failure, warning: String) -> Failure {
    match failure {
        Failure::Local(error) => Failure::LocalWithWarning { error: Box::new(error), warning },
        other => other,
    }
}

fn service() -> Result<SpaceService, Failure> {
    let relay = GitVaneAccountRelay::from_environment(crate::BUILD_ACCOUNT_RELAY_URL)?;
    let store = store::open_peer_sql_store(&data_dir::app_data_dir()?)?;
    Ok(SpaceService::new(Arc::new(relay), Arc::new(store)))
}

async fn repository(global: &GlobalArgs) -> Result<String, Failure> {
    let target = Target::open(global).await?;
    let path = target.local().and_then(|local| local.repository_path()).map(ToOwned::to_owned);
    let closed = target.close().await;
    Failure::settle(path, closed)
}

async fn offer_recovery(
    service: &SpaceService,
    space: SpaceId,
    save: SaveArgs,
) -> Result<bool, Failure> {
    let key = service.recovery_key(space).await?;
    if !stores_recovery_code(service, space, &key, save).await? {
        return Ok(false);
    }
    service.set_recovery(space, Some(&key)).await?;
    Ok(true)
}

async fn create(
    service: &SpaceService,
    label: &str,
    no_recovery: bool,
    save: SaveArgs,
) -> Result<Output, Failure> {
    if !no_recovery && !on_terminal() {
        return Err(invalid(RECOVERY_CHOICE));
    }
    let mut created = service.create(label).await?;
    let space = SpaceId::from_hex(&created.space_id)?;
    let recovery_code_set = !no_recovery
        && offer_recovery(service, space, save).await.map_err(|failure| {
            with_warning(failure, view::created_without_code(&created.space_id))
        })?;
    if recovery_code_set {
        created = service.members(space).await?;
    }
    let text = view::created(&created, recovery_code_set);
    Output::new(CREATE_COMMAND, &created, text)
}

async fn admit(
    service: &SpaceService,
    space: SpaceId,
    seat: Seat,
    fingerprint: Option<&String>,
) -> Result<Output, Failure> {
    let code = read_code(&format!("{} ", copy::SPACE_DEVICE_CODE_PROMPT))?;
    let pasted = service.read_device(space, &code).await?;
    let question = view::admission_question(pasted.label(), pasted.device(), seat);
    confirm_device(&question, pasted.device(), fingerprint)?;
    tell(&view::own_fingerprint(service.device().await?))?;
    let admission = service.admit(space, &pasted, seat).await?.encode()?;
    Output::line(ADMIT_COMMAND, &admission.as_str(), &admission.as_str())
}

async fn join(
    service: &SpaceService,
    fingerprint: Option<&String>,
    replace: bool,
) -> Result<Output, Failure> {
    let code =
        AdmissionCode::decode(&read_code(&format!("{} ", copy::SPACE_ADMISSION_CODE_PROMPT))?)?;
    let invitation = service.read_invitation(&code).await?;
    let question = view::join_question(&invitation.status(), invitation.inviter())?;
    confirm_device(&question, invitation.inviter(), fingerprint)?;
    if invitation.replaces_stored() && !replace {
        if !on_terminal() {
            return Err(invalid(REPLACE_REQUIRED));
        }
        confirm(&format!("{}\n", copy::SPACE_REPLACE_QUESTION), false)?;
    }
    let status = service.join(invitation).await?;
    Output::new(JOIN_COMMAND, &status, view::members(&status)?)
}

async fn recover(
    service: &SpaceService,
    space: SpaceId,
    label: &str,
    save: SaveArgs,
) -> Result<Output, Failure> {
    if !on_terminal() {
        return Err(invalid(RECOVERY_TERMINAL));
    }
    let recovery = RecoveryKey::from_code(&read_hidden_code(&format!(
        "{} ",
        copy::SPACE_RECOVERY_CODE_PROMPT
    ))?)?;
    let offer = service.read_recovery(space, recovery).await?;
    confirm(&view::recovery_question(&offer.status())?, false)?;
    let recovered = service.recover(offer, label).await?;
    let old_code_kept = || view::old_code_kept(&space.to_hex());
    let stored = match tell(&format!("{}\n", copy::SPACE_REPLACE_CODE)) {
        Ok(()) => stores_recovery_code(service, space, recovered.key(), save).await,
        Err(failure) => Err(failure),
    };
    if !stored.map_err(|failure| with_warning(failure, old_code_kept()))? {
        return Err(with_warning(invalid(CONFIRM_REFUSED), old_code_kept()));
    }
    let status = service
        .replace_recovery(recovered)
        .await
        .map_err(|error| with_warning(error.into(), old_code_kept()))?;
    Output::new(RECOVER_COMMAND, &status, view::members(&status)?)
}

async fn remove(
    service: &SpaceService,
    space: SpaceId,
    device: DeviceId,
    member: bool,
    yes: bool,
) -> Result<Output, Failure> {
    let id = device.to_hex();
    let members = service.members(space).await?;
    let known = members
        .devices
        .iter()
        .find(|known| known.device_id == id)
        .ok_or_else(|| refuse(RelaySpaceError::UnknownDevice))?;
    confirm(&view::removal_question(&known.label, device, member), yes)?;
    let removal = if member { Removal::MemberOf(device) } else { Removal::Device(device) };
    let outcome = service.remove(space, removal).await?;
    Output::new(REMOVE_COMMAND, &outcome, view::removed(&outcome, member, space))
}

async fn members(
    service: &SpaceService,
    space: SpaceId,
    accounts: bool,
) -> Result<Output, Failure> {
    let listing = MemberListing {
        status: service.members(space).await?,
        conflicts: service.conflicts(space).await?,
        removed_trusted: service.removed_trusted(space).await?,
        accounts: if accounts { service.account_names(space).await? } else { BTreeMap::new() },
    };
    Output::new(MEMBERS_COMMAND, &listing, view::listing(&listing)?)
}

async fn link(
    service: &SpaceService,
    space: SpaceId,
    path: &str,
    moves_from: Option<SpaceId>,
    yes: bool,
) -> Result<Output, Failure> {
    confirm(&format!("{}\n", copy::SPACE_LINK_CONSEQUENCE), yes)?;
    let attempt = |confirmed| async move {
        service.link(space, path.to_owned(), confirmed, moves_from).await.map_err(|error| {
            let earlier = match &error {
                Error::RelaySpace { reason: RelaySpaceError::LinkedElsewhere { space } } => {
                    Some(SpaceId::from_bytes(*space).to_hex())
                }
                _ => None,
            };
            match earlier {
                Some(earlier) => with_warning(error.into(), view::linked_elsewhere(&earlier)),
                None => error.into(),
            }
        })
    };
    let mut outcome = attempt(yes).await?;
    if !outcome.linked {
        confirm(&view::clones_question(&outcome), false)?;
        outcome = attempt(true).await?;
    }
    Output::new(LINK_COMMAND, &outcome, view::linked(&outcome))
}

async fn sync(
    service: &SpaceService,
    space: SpaceId,
    acknowledge: bool,
) -> Result<Output, Failure> {
    let report = service.sync(space).await?;
    if acknowledge && let Some(last) = report.notices.changes.last() {
        service.mark_seen(space, last.record).await?;
    }
    Output::new(SYNC_COMMAND, &report, view::synced(&report, space)?)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CodeIndexState {
    space_id: String,
    code_index_sharing: CodeSharing,
}

async fn code_index(
    service: &SpaceService,
    space: SpaceId,
    state: Option<String>,
) -> Result<Output, Failure> {
    let space_id = space.to_hex();
    if !service.list().await?.iter().any(|known| known.space_id == space_id) {
        return Err(invalid(UNKNOWN_SPACE));
    }
    if let Some(state) = state {
        service.set_code_sharing(space, state == SHARING_ON).await?;
    }
    let code_index_sharing = service.code_sharing(space).await?;
    let text = match code_index_sharing {
        CodeSharing::On => copy::SPACE_CODE_INDEX_ON,
        CodeSharing::Off | CodeSharing::Unavailable => copy::SPACE_CODE_INDEX_OFF,
    };
    let report = CodeIndexState { space_id, code_index_sharing };
    Output::new(CODE_INDEX_COMMAND, &report, format!("{text}\n"))
}

pub async fn run(command: SpaceCommand, global: &GlobalArgs) -> Result<Output, Failure> {
    let service = service()?;
    match command {
        SpaceCommand::List { account: false } => {
            let spaces = service.list().await?;
            Output::new(LIST_COMMAND, &spaces, view::spaces(&spaces))
        }
        SpaceCommand::List { account: true } => {
            let spaces = service.account_spaces().await?;
            Output::new(LIST_COMMAND, &spaces, view::account_spaces(&spaces))
        }
        SpaceCommand::Create { label, no_recovery, save } => {
            create(&service, &label, no_recovery, save).await
        }
        SpaceCommand::DeviceCode { label } => {
            let code = service.device_code(&label).await?;
            tell(&view::own_fingerprint(service.device().await?))?;
            Output::line(DEVICE_CODE_COMMAND, &code, &code)
        }
        SpaceCommand::Admit { space, seat, fingerprint } => {
            admit(&service, space, seat.into(), fingerprint.as_ref()).await
        }
        SpaceCommand::Join { fingerprint, replace } => {
            join(&service, fingerprint.as_ref(), replace).await
        }
        SpaceCommand::Members { space, accounts } => members(&service, space, accounts).await,
        SpaceCommand::TakeVersion { space, document, yes } => {
            confirm(&format!("{}\n", copy::SPACE_TAKE_VERSION_QUESTION), yes)?;
            let taken = service.take_space_version(space, document).await?;
            Output::new(TAKE_VERSION_COMMAND, &taken, view::version_taken(&taken))
        }
        SpaceCommand::DropTrust { space, device } => {
            service.drop_removed_trust(space, device).await?;
            Output::new(DROP_TRUST_COMMAND, &device.to_hex(), view::trust_dropped(device))
        }
        SpaceCommand::Remove { space, device, member, yes } => {
            remove(&service, space, device, member, yes).await
        }
        SpaceCommand::RecoveryCode { space, save } => {
            if !on_terminal() {
                return Err(invalid(RECOVERY_TERMINAL));
            }
            if !offer_recovery(&service, space, save).await? {
                return Err(invalid(CONFIRM_REFUSED));
            }
            Output::line(RECOVERY_CODE_COMMAND, &true, &copy::SPACE_RECOVERY_CODE_SET_LINE)
        }
        SpaceCommand::Recover { space, label, save } => {
            recover(&service, space, &label, save).await
        }
        SpaceCommand::Link { space, moves_from, yes } => {
            link(&service, space, &repository(global).await?, moves_from, yes).await
        }
        SpaceCommand::Unlink { allow_git, yes } => {
            let path = repository(global).await?;
            if allow_git {
                confirm(&format!("{}\n", copy::SPACE_GIT_CONSEQUENCE), yes)?;
            }
            let unlinked = service.unlink(path.clone()).await?;
            if allow_git {
                service.allow_git_publishing(path).await?;
            }
            Output::new(UNLINK_COMMAND, &unlinked, view::unlinked(unlinked, allow_git))
        }
        SpaceCommand::Sync { space, acknowledge } => sync(&service, space, acknowledge).await,
        SpaceCommand::CodeIndex { space, state } => code_index(&service, space, state).await,
        SpaceCommand::Delete { space, yes } => {
            confirm(&view::delete_question(space, service.deletion(space).await?), yes)?;
            let deletion = service.delete(space).await?;
            Output::new(DELETE_COMMAND, &deletion, view::deleted(deletion))
        }
    }
}
