use crate::directory_walk::open_directory_without_links;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use rustix::fs::{Mode, OFlags, openat};
use serde::de::value::MapAccessDeserializer;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use sha2::{Digest, Sha256};
use shared_errors::{AgentRunError, Error, Result};
use shared_types::account_registry::{AccountToolKind, LoginEmail};
use std::ffi::OsStr;
use std::fmt;
use std::fs::File;
use std::io::Read;
use std::marker::PhantomData;
use std::path::Path;

const CODEX_CREDENTIAL_FILE: &str = "auth.json";
const CLAUDE_CREDENTIAL_FILE: &str = ".credentials.json";
const CLAUDE_ACCOUNT_FILE: &str = ".claude.json";
const JSON_OBJECT_START: u8 = b'{';
const MAX_LOGIN_EMAIL_BYTES: usize = 254;
const CREDENTIAL_BYTE_CAP: u64 = 1_048_576;
const CREDENTIAL_FLAGS: OFlags =
    OFlags::RDONLY.union(OFlags::NOFOLLOW).union(OFlags::NONBLOCK).union(OFlags::CLOEXEC);

fn unavailable() -> Error {
    Error::AgentRun { reason: AgentRunError::Persistence }
}

fn open_directory(path: &Path) -> Result<File> {
    if !path.is_absolute() {
        return Err(unavailable());
    }
    open_directory_without_links(path).ok_or_else(unavailable)
}

fn credential_name(tool: AccountToolKind) -> Result<&'static OsStr> {
    match tool {
        AccountToolKind::Codex => Ok(OsStr::new(CODEX_CREDENTIAL_FILE)),
        AccountToolKind::ClaudeCode => Ok(OsStr::new(CLAUDE_CREDENTIAL_FILE)),
        AccountToolKind::Antigravity => Err(unavailable()),
    }
}

fn read_file(directory: &File, name: &OsStr) -> Result<Option<Vec<u8>>> {
    let mut file = match openat(directory, name, CREDENTIAL_FLAGS, Mode::empty()) {
        Ok(file) => File::from(file),
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(_) => return Err(unavailable()),
    };
    let metadata = file.metadata().map_err(|_| unavailable())?;
    if !metadata.is_file() || metadata.len() > CREDENTIAL_BYTE_CAP {
        return Err(unavailable());
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut file)
        .take(CREDENTIAL_BYTE_CAP + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unavailable())?;
    if bytes.len() as u64 > CREDENTIAL_BYTE_CAP {
        return Err(unavailable());
    }
    Ok(Some(bytes))
}

fn require_json_object(bytes: &[u8]) -> Result<()> {
    if bytes.trim_ascii_start().first() != Some(&JSON_OBJECT_START) {
        return Err(unavailable());
    }
    Ok(())
}

#[derive(PartialEq, Eq)]
pub struct CodexLoginStamp([u8; 32]);

pub fn codex_login_stamp(profile_root: &Path, profile: &Path) -> Result<Option<CodexLoginStamp>> {
    if profile.parent() != Some(profile_root) {
        return Err(unavailable());
    }
    let directory = open_directory(profile)?;
    let Some(bytes) = read_file(&directory, credential_name(AccountToolKind::Codex)?)? else {
        return Ok(None);
    };
    let document: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|_| Error::ModelProviderLoginCredentialPending)?;
    let auth: CodexAuth = serde_json::from_value(document).map_err(|_| unavailable())?;
    Ok(non_empty(auth.tokens.and_then(|tokens| tokens.0.access_token))
        .map(|token| CodexLoginStamp(Sha256::digest(token.as_bytes()).into())))
}

#[derive(Clone)]
pub struct VendorSignIn {
    pub signed_in: bool,
    pub email: LoginEmail,
}

struct ObjectOnly<T>(T);

struct ObjectVisitor<T>(PhantomData<T>);

impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
    type Value = ObjectOnly<T>;

    fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str("a JSON object")
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> std::result::Result<Self::Value, A::Error> {
        T::deserialize(MapAccessDeserializer::new(map)).map(ObjectOnly)
    }
}

impl<'de, T: Deserialize<'de>> Deserialize<'de> for ObjectOnly<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        deserializer.deserialize_map(ObjectVisitor(PhantomData))
    }
}

#[derive(Deserialize)]
struct CodexAuth {
    tokens: Option<ObjectOnly<CodexTokens>>,
}

#[derive(Deserialize)]
struct CodexTokens {
    id_token: Option<String>,
    access_token: Option<String>,
}

#[derive(Deserialize)]
struct IdTokenClaims {
    email: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeAccountFile {
    oauth_account: Option<ObjectOnly<ClaudeOAuthAccount>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeOAuthAccount {
    email_address: Option<String>,
}

fn non_empty(text: Option<String>) -> Option<String> {
    text.filter(|text| !text.is_empty())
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

pub(crate) fn classify(found: Result<Option<String>>) -> LoginEmail {
    match found {
        Ok(None) => LoginEmail::Absent,
        Ok(Some(email)) if plausible_email(&email) => LoginEmail::Known(email),
        Ok(Some(_)) | Err(_) => LoginEmail::Unreadable,
    }
}

fn codex_email(credential: &[u8]) -> Result<Option<String>> {
    let auth: CodexAuth = serde_json::from_slice(credential).map_err(|_| unavailable())?;
    let Some(token) = non_empty(auth.tokens.and_then(|tokens| tokens.0.id_token)) else {
        return Ok(None);
    };
    let payload = token.split('.').nth(1).ok_or_else(unavailable)?.trim_end_matches('=');
    let claims = URL_SAFE_NO_PAD.decode(payload).map_err(|_| unavailable())?;
    require_json_object(&claims)?;
    let claims: IdTokenClaims = serde_json::from_slice(&claims).map_err(|_| unavailable())?;
    Ok(non_empty(claims.email))
}

fn claude_email(directory: &File) -> Result<Option<String>> {
    let Some(bytes) = read_file(directory, OsStr::new(CLAUDE_ACCOUNT_FILE))? else {
        return Ok(None);
    };
    require_json_object(&bytes)?;
    let account: ClaudeAccountFile = serde_json::from_slice(&bytes).map_err(|_| unavailable())?;
    Ok(non_empty(account.oauth_account.and_then(|account| account.0.email_address)))
}

pub fn vendor_sign_in(
    tool: AccountToolKind,
    profile_root: &Path,
    profile: &Path,
) -> Result<VendorSignIn> {
    if profile.parent() != Some(profile_root) {
        return Err(unavailable());
    }
    let directory = open_directory(profile)?;
    let Some(credential) = read_file(&directory, credential_name(tool)?)? else {
        return Ok(VendorSignIn { signed_in: false, email: LoginEmail::Absent });
    };
    require_json_object(&credential)?;
    serde_json::from_slice::<serde_json::Value>(&credential).map_err(|_| unavailable())?;
    let email = classify(match tool {
        AccountToolKind::Codex => codex_email(&credential),
        AccountToolKind::ClaudeCode => claude_email(&directory),
        AccountToolKind::Antigravity => return Err(unavailable()),
    });
    Ok(VendorSignIn { signed_in: true, email })
}
