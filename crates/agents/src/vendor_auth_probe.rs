use shared_errors::{AgentToolingRejection, Error, Result};
use shared_types::account_registry::LoginEmail;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::SystemTime;

const CODEX_SIGN_IN_FILE: &str = "auth.json";
const MAX_LOGIN_EMAIL_BYTES: usize = 254;

#[derive(Clone)]
pub struct VendorSignIn {
    pub signed_in: bool,
    pub email: LoginEmail,
}

#[derive(PartialEq, Eq)]
pub struct CodexLoginStamp {
    modified: SystemTime,
    inode: u64,
    size: u64,
}

pub(crate) fn refused(cause: impl std::fmt::Display) -> Error {
    Error::ModelProviderLoginRejected { detail: cause.to_string() }
}

pub(crate) fn own_folder(root: &Path, profile: &Path) -> Result<bool> {
    let refused_path = || Error::AgentTooling { reason: AgentToolingRejection::PathRejected };
    if profile.parent() != Some(root) {
        return Err(refused_path());
    }
    match std::fs::symlink_metadata(profile) {
        Ok(found) if found.is_dir() => Ok(true),
        Ok(_) => Err(refused_path()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) => Err(refused(error)),
    }
}

pub fn codex_login_stamp(profile_root: &Path, profile: &Path) -> Result<Option<CodexLoginStamp>> {
    if !own_folder(profile_root, profile)? {
        return Err(Error::ModelProviderLoginUnavailable);
    }
    match std::fs::symlink_metadata(profile.join(CODEX_SIGN_IN_FILE)) {
        Ok(found) if !found.is_file() => Err(Error::ModelProviderLoginUnavailable),
        Ok(found) if found.len() == 0 => Ok(None),
        Ok(found) => Ok(Some(CodexLoginStamp {
            modified: found.modified().map_err(refused)?,
            inode: found.ino(),
            size: found.len(),
        })),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(refused(error)),
    }
}

fn plausible_email(email: &str) -> bool {
    email.len() <= MAX_LOGIN_EMAIL_BYTES
        && email
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || character.is_ascii_punctuation())
        && email.split_once('@').is_some_and(|(local, domain)| {
            !local.is_empty() && !domain.is_empty() && !domain.contains('@')
        })
}

pub(crate) fn classify(found: Option<String>) -> LoginEmail {
    match found {
        None => LoginEmail::Absent,
        Some(email) if plausible_email(&email) => LoginEmail::Known(email),
        Some(_) => LoginEmail::Unreadable,
    }
}
