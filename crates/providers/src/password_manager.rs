use std::ffi::OsString;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use agents::{CapturedOutput, ChildCapture, ChildCaptureError, ChildCaptureOptions, capture_child};
use semver::Version;
use serde::{Deserialize, Serialize};
use shared_errors::{Error, JobCancellationCause, PasswordManagerError, Result};
use team_docs::Zeroizing;

pub const ONE_PASSWORD_PROGRAM: &str = "op";

const MINIMUM_VERSION: Version = Version::new(2, 23, 0);
const VARIABLE_PREFIX: &[u8] = b"OP_";
const CONFIG_DIRECTORY_VARIABLE: &str = "OP_CONFIG_DIR";
const FIXED_VARIABLES: [(&str, &str); 2] =
    [("OP_BIOMETRIC_UNLOCK_ENABLED", "true"), ("OP_CACHE", "false")];
const NEUTRAL_DIRECTORY: &str = "/";
const APPROVAL_TIMEOUT: Duration = Duration::from_secs(120);
const DRAIN_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
const MAX_JSON_ESCAPE_BYTES: usize = 6;
const TEMPLATE_BYTES: usize = 1024;
const CATEGORY: &str = "LOGIN";
const QUERY_KEY: &str = "password_manager";
const CANCELLED: &str = "saving to the password manager was cancelled";
const REASONS: [(&str, PasswordManagerError); 8] = [
    ("authorization prompt dismissed", PasswordManagerError::Declined),
    ("authorization timeout", PasswordManagerError::Locked),
    ("not currently signed in", PasswordManagerError::Locked),
    ("account is not signed in", PasswordManagerError::Locked),
    ("authorized to access this resource", PasswordManagerError::NoVaultAccess),
    ("not have permission", PasswordManagerError::NoVaultAccess),
    ("not have the right permissions", PasswordManagerError::NoVaultAccess),
    ("connecting to desktop app", PasswordManagerError::AppUnavailable),
];

#[derive(Clone)]
pub struct SecretItem {
    pub title: String,
    pub username: String,
    pub secret: Zeroizing<String>,
    pub notes: String,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PasswordAccount {
    #[serde(rename = "account_uuid")]
    pub id: String,
    pub email: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct PasswordVault {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VaultTarget {
    pub account: String,
    pub vault: String,
}

pub trait PasswordManager: Send + Sync {
    fn accounts(&self, cancelled: &AtomicBool) -> Result<Vec<PasswordAccount>>;
    fn vaults(&self, account: &str, cancelled: &AtomicBool) -> Result<Vec<PasswordVault>>;
    fn save(&self, item: &SecretItem, target: &VaultTarget, cancelled: &AtomicBool) -> Result<()>;
}

pub struct OnePassword {
    program: PathBuf,
    environment: Vec<(OsString, OsString)>,
}

#[derive(Serialize)]
struct Template<'a> {
    title: &'a str,
    category: &'static str,
    tags: &'a [String],
    fields: [TemplateField<'a>; 3],
}

#[derive(Serialize)]
struct TemplateField<'a> {
    id: &'static str,
    label: &'static str,
    #[serde(rename = "type")]
    kind: &'static str,
    purpose: &'static str,
    value: &'a str,
}

fn refused(reason: PasswordManagerError) -> Error {
    Error::PasswordManager { reason }
}

fn failed<E>(_: E) -> Error {
    refused(PasswordManagerError::Failed)
}

fn reason(stderr: &CapturedOutput) -> PasswordManagerError {
    let text = String::from_utf8_lossy(&stderr.bytes).to_lowercase();
    let known = REASONS.iter().find(|(phrase, _)| text.contains(phrase));
    known.map_or(PasswordManagerError::Failed, |(_, reason)| *reason)
}

fn template(item: &SecretItem) -> Result<Zeroizing<Vec<u8>>> {
    let field = |id, kind, purpose, value| TemplateField { id, label: id, kind, purpose, value };
    let texts = [&item.title, &item.username, &*item.secret, &item.notes];
    let length: usize = texts.into_iter().chain(&item.tags).map(String::len).sum();
    let capacity = TEMPLATE_BYTES + (length + item.tags.len()) * MAX_JSON_ESCAPE_BYTES;
    let mut json = Zeroizing::new(Vec::<u8>::with_capacity(capacity));
    let template = Template {
        title: &item.title,
        category: CATEGORY,
        tags: &item.tags,
        fields: [
            field("username", "STRING", "USERNAME", &item.username),
            field("password", "CONCEALED", "PASSWORD", &item.secret),
            field("notesPlain", "STRING", "NOTES", &item.notes),
        ],
    };
    serde_json::to_writer(&mut *json, &template).map_err(failed)?;
    Ok(json)
}

fn stop(child: &mut Child) -> Result<()> {
    child.kill().map_err(failed)?;
    child.wait().map_err(failed)?;
    Ok(())
}

impl OnePassword {
    pub fn new(
        program: PathBuf,
        environment: impl IntoIterator<Item = (OsString, OsString)>,
    ) -> Self {
        let environment = environment
            .into_iter()
            .filter(|(name, _)| {
                name == CONFIG_DIRECTORY_VARIABLE
                    || !name.as_encoded_bytes().starts_with(VARIABLE_PREFIX)
            })
            .collect();
        Self { program, environment }
    }

    fn run(
        &self,
        arguments: &[&str],
        input: Option<&[u8]>,
        cancelled: &AtomicBool,
    ) -> Result<ChildCapture> {
        let (stdin, stdout) = match input {
            Some(_) => (Stdio::piped(), Stdio::null()),
            None => (Stdio::null(), Stdio::piped()),
        };
        let mut child = Command::new(&self.program)
            .args(arguments)
            .env_clear()
            .envs(self.environment.iter().map(|(name, value)| (name, value)))
            .envs(FIXED_VARIABLES)
            .current_dir(NEUTRAL_DIRECTORY)
            .stdin(stdin)
            .stdout(stdout)
            .stderr(Stdio::piped())
            .spawn()
            .map_err(failed)?;
        let options = ChildCaptureOptions {
            input,
            max_output_bytes: MAX_OUTPUT_BYTES,
            truncate: true,
            timeout: Some(APPROVAL_TIMEOUT),
            drain_timeout: DRAIN_TIMEOUT,
            cancelled: Some(cancelled),
        };
        let capture = match capture_child(&mut child, options) {
            Ok(capture) => capture,
            Err(error) => {
                stop(&mut child)?;
                return Err(match error {
                    ChildCaptureError::Cancelled => Error::JobCancelled {
                        query_key: QUERY_KEY.to_owned(),
                        sequence: 0,
                        reason: CANCELLED.to_owned(),
                        cause: JobCancellationCause::RequestedByUser,
                    },
                    ChildCaptureError::TimedOut => refused(PasswordManagerError::TimedOut),
                    ChildCaptureError::OutputLimit
                    | ChildCaptureError::DrainExpired
                    | ChildCaptureError::Io(_) => refused(PasswordManagerError::Failed),
                });
            }
        };
        if !capture.status.success() {
            return Err(refused(reason(&capture.stderr)));
        }
        Ok(capture)
    }

    fn check_version(&self, cancelled: &AtomicBool) -> Result<()> {
        let capture = self.run(&["--version"], None, cancelled)?;
        let text = std::str::from_utf8(&capture.stdout.bytes).map_err(failed)?;
        let release = text.trim().split(['-', '+']).next().ok_or_else(|| failed(()))?;
        if Version::parse(release).map_err(failed)? < MINIMUM_VERSION {
            return Err(refused(PasswordManagerError::TooOld));
        }
        Ok(())
    }
}

impl PasswordManager for OnePassword {
    fn accounts(&self, cancelled: &AtomicBool) -> Result<Vec<PasswordAccount>> {
        self.check_version(cancelled)?;
        let capture = self.run(&["account", "list", "--format=json"], None, cancelled)?;
        let accounts: Vec<_> = serde_json::from_slice(&capture.stdout.bytes).map_err(failed)?;
        if accounts.is_empty() {
            return Err(refused(PasswordManagerError::AppUnavailable));
        }
        Ok(accounts)
    }

    fn vaults(&self, account: &str, cancelled: &AtomicBool) -> Result<Vec<PasswordVault>> {
        let account = format!("--account={account}");
        let capture = self.run(&["vault", "list", &account, "--format=json"], None, cancelled)?;
        serde_json::from_slice(&capture.stdout.bytes).map_err(failed)
    }

    fn save(&self, item: &SecretItem, target: &VaultTarget, cancelled: &AtomicBool) -> Result<()> {
        let json = template(item)?;
        let account = format!("--account={}", target.account);
        let vault = format!("--vault={}", target.vault);
        let arguments: [&str; 6] = ["item", "create", "-", &vault, &account, "--format=json"];
        self.run(&arguments, Some(&json), cancelled)?;
        Ok(())
    }
}
