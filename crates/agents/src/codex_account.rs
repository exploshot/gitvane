use crate::cli_driver::CODEX_HOME_KEY;
use crate::vendor_auth_probe::{VendorSignIn, classify, own_folder};
use crate::vendor_program::{ErrorOutput, VendorProgram};
use serde::Deserialize;
use serde_json::{Value, json};
use shared_errors::{Error, Result};
use shared_types::account_registry::LoginEmail;
use std::ffi::OsString;
use std::path::Path;

const HOME_KEY: &str = "HOME";
const CONFIG_HOME_KEY: &str = "XDG_CONFIG_HOME";
const APP_SERVER_ARGUMENTS: [&str; 1] = ["app-server"];
const LOGIN_STATUS_ARGUMENTS: [&str; 2] = ["login", "status"];
const SIGNED_OUT_LINE: &[u8] = b"Not logged in";
const SIGNED_OUT_EXIT: i32 = 1;
const INITIALIZE_ID: u64 = 0;
const ACCOUNT_READ_ID: u64 = 1;
const INITIALIZE_METHOD: &str = "initialize";
const INITIALIZED_METHOD: &str = "initialized";
const ACCOUNT_READ_METHOD: &str = "account/read";
const CLIENT_NAME: &str = "gitvane";
const CLIENT_TITLE: &str = "GitVane";
const CHATGPT_ACCOUNT: &str = "chatgpt";
const API_KEY_ACCOUNT: &str = "apiKey";

#[derive(Deserialize)]
struct Reply {
    id: Option<Value>,
    method: Option<String>,
    result: Option<Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountRead {
    account: Option<Account>,
    requires_openai_auth: bool,
}

#[derive(Deserialize)]
struct Account {
    #[serde(rename = "type")]
    kind: String,
    email: Option<String>,
}

pub fn codex_account_environment(profile: &Path) -> Result<[(OsString, OsString); 3]> {
    if !profile.is_absolute() {
        return Err(Error::ModelProviderLoginUnavailable);
    }
    Ok([HOME_KEY, CONFIG_HOME_KEY, CODEX_HOME_KEY].map(|key| (key.into(), profile.into())))
}

pub fn codex_sign_in(program: &Path, root: &Path, profile: &Path) -> Result<VendorSignIn> {
    if !own_folder(root, profile)? {
        return Ok(VendorSignIn { signed_in: false, email: LoginEmail::Absent });
    }
    match account_read(program, profile) {
        Ok(sign_in) => Ok(sign_in),
        Err(cause) => login_status(program, profile).map_err(|error| error.with_cleanup(cause)),
    }
}

fn account_read(program: &Path, profile: &Path) -> Result<VendorSignIn> {
    let mut server = VendorProgram::start(
        program,
        profile,
        &APP_SERVER_ARGUMENTS,
        codex_account_environment(profile)?,
        ErrorOutput::Dropped,
    )?;
    let client =
        json!({"name": CLIENT_NAME, "title": CLIENT_TITLE, "version": env!("CARGO_PKG_VERSION")});
    server.say(
        &json!({"id": INITIALIZE_ID, "method": INITIALIZE_METHOD, "params": {"clientInfo": client}})
            .to_string(),
    )?;
    result_of(&mut server, INITIALIZE_ID)?;
    server.say(&json!({"method": INITIALIZED_METHOD}).to_string())?;
    server.say(
        &json!({"id": ACCOUNT_READ_ID, "method": ACCOUNT_READ_METHOD, "params": {"refreshToken": false}})
            .to_string(),
    )?;
    let answer: AccountRead = serde_json::from_value(result_of(&mut server, ACCOUNT_READ_ID)?)
        .map_err(|_| Error::ModelProviderLoginUnavailable)?;
    match answer.account {
        Some(account) if account.kind == CHATGPT_ACCOUNT => {
            Ok(VendorSignIn { signed_in: true, email: classify(account.email) })
        }
        Some(account) if account.kind == API_KEY_ACCOUNT => {
            Ok(VendorSignIn { signed_in: true, email: LoginEmail::Absent })
        }
        None if answer.requires_openai_auth => {
            Ok(VendorSignIn { signed_in: false, email: LoginEmail::Absent })
        }
        Some(_) | None => Err(Error::ModelProviderLoginUnavailable),
    }
}

fn result_of(server: &mut VendorProgram, id: u64) -> Result<Value> {
    let wanted = Value::from(id);
    while let Some(line) = server.line()? {
        let reply: Reply =
            serde_json::from_slice(&line).map_err(|_| Error::ModelProviderLoginUnavailable)?;
        if reply.method.is_none() && reply.id.as_ref() == Some(&wanted) {
            return reply.result.ok_or(Error::ModelProviderLoginUnavailable);
        }
    }
    Err(Error::ModelProviderLoginUnavailable)
}

fn login_status(program: &Path, profile: &Path) -> Result<VendorSignIn> {
    let (exit, answer) = VendorProgram::start(
        program,
        profile,
        &LOGIN_STATUS_ARGUMENTS,
        codex_account_environment(profile)?,
        ErrorOutput::Read,
    )?
    .finish()?;
    let signed_out = exit.code() == Some(SIGNED_OUT_EXIT)
        && answer.split(|byte| *byte == b'\n').any(|line| line.trim_ascii() == SIGNED_OUT_LINE);
    if exit.success() || signed_out {
        Ok(VendorSignIn { signed_in: !signed_out, email: LoginEmail::Absent })
    } else {
        Err(Error::ModelProviderLoginUnavailable)
    }
}
