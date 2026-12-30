use crate::cli_driver::CLAUDE_CONFIG_DIR_KEY;
use crate::vendor_auth_probe::{VendorSignIn, classify, own_folder, refused};
use crate::vendor_program::{ErrorOutput, VendorProgram};
use serde::Deserialize;
use shared_errors::{Error, Result};
use shared_types::account_registry::LoginEmail;
use std::ffi::OsString;
use std::path::Path;
use std::process::ExitStatus;

const ANTHROPIC_CONFIG_DIR_KEY: &str = "ANTHROPIC_CONFIG_DIR";
const ANTHROPIC_DIRECTORY: &str = "anthropic";
const HOME_KEY: &str = "HOME";
const USER_KEYS: [&str; 2] = ["USER", "LOGNAME"];
const STATUS_ARGUMENTS: [&str; 3] = ["auth", "status", "--json"];
const LOGOUT_ARGUMENTS: [&str; 2] = ["auth", "logout"];
const SUBSCRIPTION_METHOD: &str = "claude.ai";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AuthStatus {
    logged_in: bool,
    auth_method: Option<String>,
    email: Option<String>,
}

pub fn claude_config_environment(profile: &Path) -> Result<[(OsString, OsString); 2]> {
    if !profile.is_absolute() {
        return Err(Error::ModelProviderLoginUnavailable);
    }
    Ok([
        (CLAUDE_CONFIG_DIR_KEY.into(), profile.into()),
        (ANTHROPIC_CONFIG_DIR_KEY.into(), profile.join(ANTHROPIC_DIRECTORY).into()),
    ])
}

pub fn claude_account_environment(profile: &Path) -> Result<Vec<(OsString, OsString)>> {
    let home = std::env::var_os(HOME_KEY)
        .filter(|home| !home.is_empty())
        .ok_or(Error::ModelProviderLoginUnavailable)?;
    let mut environment = vec![(OsString::from(HOME_KEY), home)];
    environment.extend(
        USER_KEYS
            .iter()
            .filter_map(|key| std::env::var_os(key).map(|value| (OsString::from(key), value))),
    );
    environment.extend(claude_config_environment(profile)?);
    Ok(environment)
}

pub fn claude_sign_in(program: &Path, root: &Path, profile: &Path) -> Result<VendorSignIn> {
    if !own_folder(root, profile)? {
        return Ok(VendorSignIn { signed_in: false, email: LoginEmail::Absent });
    }
    let (exit, answer) = ask(program, profile, &STATUS_ARGUMENTS)?;
    let status: AuthStatus = serde_json::from_slice(&answer).map_err(|_| refused(exit))?;
    Ok(VendorSignIn {
        signed_in: status.logged_in && status.auth_method.as_deref() == Some(SUBSCRIPTION_METHOD),
        email: classify(status.email),
    })
}

pub fn claude_sign_out(program: &Path, root: &Path, profile: &Path) -> Result<()> {
    own_folder(root, profile)?;
    let (exit, _) = ask(program, profile, &LOGOUT_ARGUMENTS)?;
    if exit.success() { Ok(()) } else { Err(refused(exit)) }
}

fn ask(program: &Path, profile: &Path, arguments: &[&str]) -> Result<(ExitStatus, Vec<u8>)> {
    VendorProgram::start(
        program,
        profile,
        arguments,
        claude_account_environment(profile)?,
        ErrorOutput::Dropped,
    )?
    .finish()
}
