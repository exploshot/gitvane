use rustix::fs::{AtFlags, Mode, OFlags, open, openat, renameat, unlinkat};
use sha2::{Digest, Sha256};
use shared_errors::{AgentRunError, Error, Result};
use shared_types::account_registry::AccountToolKind;
use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path};

const ROOT_DIRECTORY: &str = "/";
const CODEX_CREDENTIAL_FILE: &str = "auth.json";
const CLAUDE_CREDENTIAL_FILE: &str = ".credentials.json";
const CODEX_REFRESHED_CREDENTIAL_FILE: &str = ".gitvane-auth.json";
const REFRESHED_CREDENTIAL_VERSION: u64 = 1;
const CREDENTIAL_BYTE_CAP: u64 = 1_048_576;
const DIRECTORY_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::NOFOLLOW).union(OFlags::CLOEXEC);
const CREDENTIAL_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::NONBLOCK).union(OFlags::CLOEXEC);
const CREATE_FLAGS: OFlags = OFlags::WRONLY
    .union(OFlags::CREATE)
    .union(OFlags::EXCL)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const TEMPORARY_CREDENTIAL_PREFIX: &str = ".credential-";
const TEMPORARY_NAME_BYTES: usize = 16;
const PRIVATE_CREDENTIAL_MODE: u32 = 0o600;

fn unavailable() -> Error {
    Error::AgentRun { reason: AgentRunError::Persistence }
}

fn open_directory(path: &Path) -> Result<File> {
    if !path.is_absolute() {
        return Err(unavailable());
    }
    let mut directory = File::from(
        open(Path::new(ROOT_DIRECTORY), DIRECTORY_FLAGS, Mode::empty())
            .map_err(|_| unavailable())?,
    );
    for component in path.components() {
        match component {
            Component::RootDir => {}
            Component::Normal(name) => {
                directory = File::from(
                    openat(&directory, name, DIRECTORY_FLAGS, Mode::empty())
                        .map_err(|_| unavailable())?,
                );
            }
            _ => return Err(unavailable()),
        }
    }
    Ok(directory)
}

fn credential_name(tool: AccountToolKind) -> &'static OsStr {
    match tool {
        AccountToolKind::Codex => OsStr::new(CODEX_CREDENTIAL_FILE),
        AccountToolKind::ClaudeCode => OsStr::new(CLAUDE_CREDENTIAL_FILE),
    }
}

fn read_credential(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
) -> Result<Option<Vec<u8>>> {
    if profile.parent() != Some(profile_root) {
        return Err(unavailable());
    }
    let directory = open_directory(profile)?;
    read_credential_in_directory(&directory, credential_name(tool))
}

fn read_credential_in_directory(directory: &File, name: &OsStr) -> Result<Option<Vec<u8>>> {
    let mut credential = match openat(directory, name, CREDENTIAL_FLAGS, Mode::empty()) {
        Ok(credential) => File::from(credential),
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(_) => return Err(unavailable()),
    };
    let metadata = credential.metadata().map_err(|_| unavailable())?;
    if !metadata.is_file() {
        return Err(unavailable());
    }
    if metadata.len() > CREDENTIAL_BYTE_CAP {
        return Err(unavailable());
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut credential)
        .take(CREDENTIAL_BYTE_CAP + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unavailable())?;
    if bytes.len() as u64 > CREDENTIAL_BYTE_CAP {
        return Err(unavailable());
    }
    let valid = serde_json::from_slice::<serde_json::Value>(&bytes)
        .map(|value| value.is_object())
        .map_err(|_| unavailable())?;
    if !valid {
        return Err(unavailable());
    }
    Ok(Some(bytes))
}

fn credential_digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn read_effective_credential_in_directory(
    tool: AccountToolKind,
    directory: &File,
) -> Result<Option<Vec<u8>>> {
    let Some(base) = read_credential_in_directory(directory, credential_name(tool))? else {
        return Ok(None);
    };
    if tool != AccountToolKind::Codex {
        return Ok(Some(base));
    }
    let Some(overlay) =
        read_credential_in_directory(directory, OsStr::new(CODEX_REFRESHED_CREDENTIAL_FILE))?
    else {
        return Ok(Some(base));
    };
    let value: serde_json::Value = serde_json::from_slice(&overlay).map_err(|_| unavailable())?;
    if value.get("version").and_then(serde_json::Value::as_u64)
        != Some(REFRESHED_CREDENTIAL_VERSION)
    {
        return Err(unavailable());
    }
    let base_digest =
        value.get("base_sha256").and_then(serde_json::Value::as_str).ok_or_else(unavailable)?;
    if base_digest != credential_digest(&base) {
        return Ok(Some(base));
    }
    let credential = value
        .get("credential")
        .filter(|credential| credential.is_object())
        .ok_or_else(unavailable)?;
    let bytes = serde_json::to_vec(credential).map_err(|_| unavailable())?;
    if bytes.len() > CREDENTIAL_BYTE_CAP as usize {
        return Err(unavailable());
    }
    Ok(Some(bytes))
}

pub fn replace_selected_cli_credential_if_unchanged(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
    expected: &[u8],
    bytes: &[u8],
) -> Result<()> {
    replace_selected_cli_credential_with_pre_publish(
        tool,
        profile_root,
        profile,
        expected,
        bytes,
        || {},
    )
}

#[cfg(feature = "test-support")]
pub fn replace_selected_cli_credential_with_pre_publish_for_test(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
    expected: &[u8],
    bytes: &[u8],
    before_publish: impl FnOnce(),
) -> Result<()> {
    replace_selected_cli_credential_with_pre_publish(
        tool,
        profile_root,
        profile,
        expected,
        bytes,
        before_publish,
    )
}

fn replace_selected_cli_credential_with_pre_publish(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
    expected: &[u8],
    bytes: &[u8],
    before_publish: impl FnOnce(),
) -> Result<()> {
    if tool != AccountToolKind::Codex
        || profile.parent() != Some(profile_root)
        || bytes.len() > CREDENTIAL_BYTE_CAP as usize
    {
        return Err(unavailable());
    }
    let valid = serde_json::from_slice::<serde_json::Value>(bytes)
        .map(|value| value.is_object())
        .map_err(|_| unavailable())?;
    if !valid {
        return Err(unavailable());
    }
    let directory = open_directory(profile)?;
    let base =
        read_credential_in_directory(&directory, credential_name(tool))?.ok_or_else(unavailable)?;
    let current = read_effective_credential_in_directory(tool, &directory)?;
    if !matches!(current, Some(ref current) if current == expected) {
        return Err(unavailable());
    }
    let credential: serde_json::Value = serde_json::from_slice(bytes).map_err(|_| unavailable())?;
    let record = serde_json::json!({
        "version": REFRESHED_CREDENTIAL_VERSION,
        "base_sha256": credential_digest(&base),
        "credential": credential,
    });
    let record = serde_json::to_vec(&record).map_err(|_| unavailable())?;
    if record.len() > CREDENTIAL_BYTE_CAP as usize {
        return Err(unavailable());
    }
    let mut random = [0_u8; TEMPORARY_NAME_BYTES];
    getrandom::fill(&mut random).map_err(|_| unavailable())?;
    let name = format!(
        "{TEMPORARY_CREDENTIAL_PREFIX}{}",
        random.iter().map(|byte| format!("{byte:02x}")).collect::<String>()
    );
    let mode = Mode::RUSR.union(Mode::WUSR);
    let mut pending = File::from(
        openat(&directory, name.as_str(), CREATE_FLAGS, mode).map_err(|_| unavailable())?,
    );
    let written = pending
        .set_permissions(std::fs::Permissions::from_mode(PRIVATE_CREDENTIAL_MODE))
        .and_then(|()| pending.write_all(&record))
        .and_then(|()| pending.sync_all());
    if written.is_err() {
        unlinkat(&directory, name.as_str(), AtFlags::empty()).map_err(|_| unavailable())?;
        return Err(unavailable());
    }
    let current = read_effective_credential_in_directory(tool, &directory);
    if !matches!(current, Ok(Some(ref current)) if current == expected) {
        unlinkat(&directory, name.as_str(), AtFlags::empty()).map_err(|_| unavailable())?;
        return Err(unavailable());
    }
    before_publish();
    if renameat(&directory, name.as_str(), &directory, CODEX_REFRESHED_CREDENTIAL_FILE).is_err() {
        unlinkat(&directory, name.as_str(), AtFlags::empty()).map_err(|_| unavailable())?;
        return Err(unavailable());
    }
    directory.sync_all().map_err(|_| unavailable())?;
    let current = read_effective_credential_in_directory(tool, &directory)?;
    if !matches!(current, Some(ref current) if current == bytes) {
        return Err(unavailable());
    }
    Ok(())
}

pub fn vendor_auth_probe(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
) -> Result<bool> {
    read_credential(tool, profile_root, profile).map(|credential| credential.is_some())
}

pub fn read_selected_cli_credential(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
) -> Result<Vec<u8>> {
    if profile.parent() != Some(profile_root) {
        return Err(unavailable());
    }
    let directory = open_directory(profile)?;
    read_effective_credential_in_directory(tool, &directory)?.ok_or_else(unavailable)
}
