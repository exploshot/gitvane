use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::sync::Arc;

use clap::{Args, Subcommand};
use gitvane_core::gitvane_account::GitVaneAccountRelay;
use gitvane_core::space_service::{GIT_PUBLISHING_CONSEQUENCE, SpaceService};
use serde::Serialize;
use shared_errors::{Error, RelaySpaceError};
use shared_types::SpaceStatus;
use team_docs::{AdmissionCode, DeviceId, RecoveryKey, Seat, SpaceId, Zeroizing, encode_hex};
use workspace_runtime::live_spaces::SpaceReport;
use workspace_runtime::space_admin::{AdminOutcome, Removal};
use workspace_runtime::space_link::LinkOutcome;

use crate::GlobalArgs;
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
const SPACE_HELP: &str = "Space ID as 32 hex characters";
const DEVICE_HELP: &str = "Device ID as 64 hex characters";
const LABEL_HELP: &str = "Name of this device that the other members see";
const FINGERPRINT_HELP: &str = "Expected fingerprint; replaces the question whether it matches";
const YES_HELP: &str = "Confirm without a prompt";
const PROMPT_OPERATION: &str = "space_prompt";
const CONFIRM_PROMPT: &str = "Continue? [y/N] ";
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
        #[arg(long, help = "Create the space without a recovery code")]
        no_recovery: bool,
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
    },
    #[command(about = "Open a space with its recovery code from standard input")]
    Recover {
        #[arg(value_parser = SpaceId::from_hex, help = SPACE_HELP)]
        space: SpaceId,
        #[arg(long, value_parser = crate::parse_text, help = LABEL_HELP)]
        label: String,
    },
    #[command(about = "Share the reviews of this repository with a space")]
    Link {
        #[arg(value_parser = SpaceId::from_hex, help = SPACE_HELP)]
        space: SpaceId,
        #[arg(long, value_parser = SpaceId::from_hex, help = "Space the repository was linked to before")]
        moves_from: Option<SpaceId>,
        #[arg(long, help = YES_HELP)]
        yes: bool,
    },
    #[command(about = "Stop sharing the reviews of this repository with its space")]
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
    #[command(about = "Delete a space for all members, or its copy on this device")]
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
struct CreateReply {
    space: SpaceStatus,
    recovery_code_set: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LinkReply {
    linked: bool,
    documents: usize,
    same_root: Vec<String>,
    unknown_root: Vec<String>,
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

fn accepts(text: &str) -> Result<bool, Failure> {
    if !on_terminal() {
        return Err(invalid(CONFIRM_REQUIRED));
    }
    tell(text)?;
    tell(CONFIRM_PROMPT)?;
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

async fn offer_recovery(service: &SpaceService, space: SpaceId) -> Result<bool, Failure> {
    let key = service.recovery_key(space).await?;
    if !accepts(&view::recovery_code(&key.to_code()))? {
        return Ok(false);
    }
    service.set_recovery(space, Some(&key)).await?;
    Ok(true)
}

async fn create(service: &SpaceService, label: &str, no_recovery: bool) -> Result<Output, Failure> {
    if !no_recovery && !on_terminal() {
        return Err(invalid(RECOVERY_CHOICE));
    }
    let space = service.create(label).await?;
    let recovery_code_set = !no_recovery
        && offer_recovery(service, SpaceId::from_hex(&space.space_id)?).await.map_err(
            |failure| with_warning(failure, view::created_without_code(&space.space_id)),
        )?;
    let text = view::created(&space, recovery_code_set);
    Output::new(CREATE_COMMAND, &CreateReply { space, recovery_code_set }, text)
}

async fn admit(
    service: &SpaceService,
    space: SpaceId,
    seat: Seat,
    fingerprint: Option<&String>,
) -> Result<Output, Failure> {
    let code = read_code(view::DEVICE_CODE_PROMPT)?;
    let pasted = service.read_device(space, &code).await?;
    let question = view::admission_question(pasted.label(), pasted.device(), seat);
    confirm_device(&question, pasted.device(), fingerprint)?;
    let admission = service.admit(space, &pasted, seat).await?.encode()?;
    Output::new(ADMIT_COMMAND, &admission.as_str(), format!("{}\n", admission.as_str()))
}

async fn join(
    service: &SpaceService,
    fingerprint: Option<&String>,
    replace: bool,
) -> Result<Output, Failure> {
    let code = AdmissionCode::decode(&read_code(view::ADMISSION_CODE_PROMPT)?)?;
    let invitation = service.read_invitation(&code).await?;
    let question = view::join_question(&invitation.status(), invitation.inviter())?;
    confirm_device(&question, invitation.inviter(), fingerprint)?;
    if invitation.replaces_stored() && !replace {
        if !on_terminal() {
            return Err(invalid(REPLACE_REQUIRED));
        }
        confirm(view::REPLACE_QUESTION, false)?;
    }
    let status = service.join(invitation).await?;
    Output::new(JOIN_COMMAND, &status, view::members(&status)?)
}

async fn recover(service: &SpaceService, space: SpaceId, label: &str) -> Result<Output, Failure> {
    if !on_terminal() {
        return Err(invalid(RECOVERY_TERMINAL));
    }
    let recovery = RecoveryKey::from_code(&read_code(view::RECOVERY_CODE_PROMPT)?)?;
    let offer = service.read_recovery(space, recovery).await?;
    confirm(&view::recovery_question(&offer.status())?, false)?;
    let recovered = service.recover(offer, label).await?;
    let old_code_kept = || view::old_code_kept(&space.to_hex());
    confirm(&view::replacement_code(&recovered.key().to_code()), false)
        .map_err(|failure| with_warning(failure, old_code_kept()))?;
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
        .ok_or(Error::RelaySpace { reason: RelaySpaceError::UnknownDevice })?;
    confirm(&view::removal_question(&known.label, device, member), yes)?;
    let removal = if member { Removal::MemberOf(device) } else { Removal::Device(device) };
    let AdminOutcome { access_refused, access_pending, held } =
        service.remove(space, removal).await?;
    let access = view::RelayAccess::new(access_refused.as_ref(), access_pending.as_ref());
    let reply = view::RemovalReply { device: id, member, access, held };
    Output::new(REMOVE_COMMAND, &reply, view::removed(&reply, &space.to_hex()))
}

async fn link(
    service: &SpaceService,
    space: SpaceId,
    path: &str,
    moves_from: Option<SpaceId>,
    yes: bool,
) -> Result<Output, Failure> {
    confirm(view::LINK_CONSEQUENCE, yes)?;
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
    let text = view::linked(outcome.documents);
    let LinkOutcome { linked, same_root, unknown_root, documents } = outcome;
    Output::new(LINK_COMMAND, &LinkReply { linked, documents, same_root, unknown_root }, text)
}

async fn sync(
    service: &SpaceService,
    space: SpaceId,
    acknowledge: bool,
) -> Result<Output, Failure> {
    let SpaceReport { outcome, access_refused, access_pending, notices } =
        service.sync(space).await?;
    if acknowledge && let Some(last) = notices.changes.last() {
        service.mark_seen(space, last.record).await?;
    }
    let reply = view::SyncReply {
        published: outcome.published,
        merged: outcome.pulled.merged,
        held: outcome.held,
        rewound: outcome.pulled.rewound,
        overdue: outcome.pulled.overdue_records + outcome.pulled.overdue_gaps,
        foreign_records: outcome.pulled.foreign_records.iter().map(DeviceId::to_hex).collect(),
        reused_operations: outcome
            .pulled
            .reused_operations
            .iter()
            .map(|(_, device)| device.to_hex())
            .collect(),
        access_refused: access_refused.map(|error| error.to_string()),
        access_pending: access_pending.map(|error| error.to_string()),
        replace_recovery_code: notices.replace_recovery_code,
        changes: notices
            .changes
            .into_iter()
            .map(|change| view::ListChange {
                record: encode_hex(change.record.as_bytes()),
                signer: change.signer.to_hex(),
                signed_by_recovery: change.signed_by_recovery,
                recovery_changed: change.recovery_changed,
                removed: change.removed,
            })
            .collect(),
    };
    Output::new(SYNC_COMMAND, &reply, view::synced(&reply, &space.to_hex())?)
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
        SpaceCommand::Create { label, no_recovery } => create(&service, &label, no_recovery).await,
        SpaceCommand::DeviceCode { label } => {
            let code = service.device_code(&label).await?;
            Output::new(DEVICE_CODE_COMMAND, &code, format!("{code}\n"))
        }
        SpaceCommand::Admit { space, seat, fingerprint } => {
            admit(&service, space, seat.into(), fingerprint.as_ref()).await
        }
        SpaceCommand::Join { fingerprint, replace } => {
            join(&service, fingerprint.as_ref(), replace).await
        }
        SpaceCommand::Members { space } => {
            let status = service.members(space).await?;
            Output::new(MEMBERS_COMMAND, &status, view::members(&status)?)
        }
        SpaceCommand::Remove { space, device, member, yes } => {
            remove(&service, space, device, member, yes).await
        }
        SpaceCommand::RecoveryCode { space } => {
            if !on_terminal() {
                return Err(invalid(RECOVERY_TERMINAL));
            }
            if !offer_recovery(&service, space).await? {
                return Err(invalid(CONFIRM_REFUSED));
            }
            Output::new(RECOVERY_CODE_COMMAND, &true, view::RECOVERY_CODE_SET.to_owned())
        }
        SpaceCommand::Recover { space, label } => recover(&service, space, &label).await,
        SpaceCommand::Link { space, moves_from, yes } => {
            link(&service, space, &repository(global).await?, moves_from, yes).await
        }
        SpaceCommand::Unlink { allow_git, yes } => {
            let path = repository(global).await?;
            if allow_git {
                confirm(&format!("{GIT_PUBLISHING_CONSEQUENCE}\n"), yes)?;
            }
            let unlinked = service.unlink(path.clone()).await?;
            if allow_git {
                service.allow_git_publishing(path).await?;
            }
            Output::new(UNLINK_COMMAND, &unlinked, view::unlinked(unlinked, allow_git))
        }
        SpaceCommand::Sync { space, acknowledge } => sync(&service, space, acknowledge).await,
        SpaceCommand::Delete { space, yes } => {
            confirm(view::DELETE_QUESTION, yes)?;
            let deletion = service.delete(space).await?;
            Output::new(DELETE_COMMAND, &deletion, view::deleted(deletion).to_owned())
        }
    }
}
