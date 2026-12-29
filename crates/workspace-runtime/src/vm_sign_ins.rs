use crate::guest_layers::host_architecture;
use agents::microvm::backend::{
    ACCOUNT_DISK_BYTES, AccountDisks, GuestLayerDisk, HOST_PROGRAM_DISK_NAME,
};
use shared_errors::{AgentRunError, Error, HostProgramKind, MicroVmRefusal, MicroVmStage, Result};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountRegistry, AccountToolKind,
};
use shared_types::host_program::{antigravity_pin, claude_code_pin};
use std::collections::HashMap;
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::Arc;
use store::account_disk::{AccountDisk, signed_in_numbers};
use store::host_program::{host_program, verified_host_program};

pub fn counted(
    registry: &AccountRegistry,
    profile_root: &Path,
) -> Result<HashMap<AccountId, usize>> {
    registry
        .accounts()
        .iter()
        .filter(|profile| {
            matches!(profile.credential, AccountCredentialReference::SubscriptionProfile)
        })
        .map(|profile| {
            let directory = profile_root.join(profile.directory_name());
            Ok((profile.id.clone(), signed_in_numbers(&directory, profile.tool)?.len()))
        })
        .collect()
}

pub fn claude_program_stored(data_dir: &Path) -> Result<bool> {
    Ok(host_program(data_dir, &claude_code_pin(host_architecture()?))?.is_some())
}

pub fn account_disks(
    data_dir: &Path,
    tool: AccountToolKind,
    account: &Arc<AccountDisk>,
) -> Result<AccountDisks> {
    let pinned = match tool {
        AccountToolKind::ClaudeCode => {
            Some((HostProgramKind::ClaudeCode, claude_code_pin as fn(_) -> _))
        }
        AccountToolKind::Antigravity => {
            Some((HostProgramKind::Antigravity, antigravity_pin as fn(_) -> _))
        }
        AccountToolKind::Codex => None,
    };
    let program = pinned
        .map(|(kind, pin)| {
            let program = verified_host_program(data_dir, &pin(host_architecture()?))?.ok_or(
                Error::MicroVmRefused {
                    stage: MicroVmStage::Artifact,
                    reason: MicroVmRefusal::ProgramMissing { program: kind },
                },
            )?;
            Ok::<_, Error>(GuestLayerDisk::new(
                HOST_PROGRAM_DISK_NAME.to_owned(),
                program.path,
                program.sha256,
                program.bytes,
            ))
        })
        .transpose()?;
    Ok(AccountDisks {
        program,
        account: account.path().to_path_buf(),
        lease: Arc::<AccountDisk>::clone(account),
    })
}

pub fn lease_for_run(
    data_dir: &Path,
    profile_root: &Path,
    profile: &AccountProfile,
    remembered: Option<NonZeroU32>,
) -> Result<(NonZeroU32, AccountDisks)> {
    let directory = agents::checked_profile_directory(profile_root, profile)?;
    let account = profile.id.to_string();
    let tool = profile.tool;
    let disk = match remembered {
        None => AccountDisk::lease_free(&directory, &profile.id, tool, ACCOUNT_DISK_BYTES)?,
        Some(number) => {
            match AccountDisk::lease_signed_in(&directory, tool, number, ACCOUNT_DISK_BYTES) {
                Ok(Some(disk)) => disk,
                Ok(None) => {
                    let reason = AgentRunError::VmSignInRequired { account, tool };
                    return Err(Error::AgentRun { reason });
                }
                Err(Error::MicroVmRefused { reason: MicroVmRefusal::AccountDiskInUse, .. }) => {
                    let reason = AgentRunError::VmSignInsInUse { account, tool };
                    return Err(Error::AgentRun { reason });
                }
                Err(error) => return Err(error),
            }
        }
    };
    let number = disk.number();
    Ok((number, account_disks(data_dir, tool, &Arc::new(disk))?))
}
