use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use shared_errors::{CredentialHelperFailure, Error, Result};

use crate::credential_helper::{PATH_SEPARATOR, SHELL_HELPER_PREFIX};

type HelperOutput = std::result::Result<Vec<u8>, CredentialHelperFailure>;

const STORE_NAME: &str = "store";
const CACHE_NAME: &str = "cache";
const FILE_OPTION: &str = "--file";
const SOCKET_OPTION: &str = "--socket";
const TIMEOUT_OPTION: &str = "--timeout";
const DEFAULT_STORE_FILE: &str = ".git-credentials";
const XDG_STORE_SUBPATH: &str = "git/credentials";
const CACHE_SOCKET_SUBPATH: &str = "git/credential/socket";
const DEFAULT_CACHE_TIMEOUT_SECONDS: u32 = 900;
const STORE_FILE_MODE: u32 = 0o600;
const LOCK_SUFFIX: &str = ".lock";
const GET_ACTION: &str = "get";
const APPROVE_ACTION: &str = "store";
const REJECT_ACTION: &str = "erase";

const USERINFO: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~')
    .remove(b'!')
    .remove(b'$')
    .remove(b'&')
    .remove(b'\'')
    .remove(b'(')
    .remove(b')')
    .remove(b'*')
    .remove(b'+')
    .remove(b',')
    .remove(b';')
    .remove(b'=');

pub(crate) enum Native {
    Store { file: PathBuf },
    Cache { socket: PathBuf, timeout: u32 },
}

pub(crate) fn resolve(helper: &str) -> Option<Native> {
    if helper.starts_with(SHELL_HELPER_PREFIX) || helper.starts_with(PATH_SEPARATOR) {
        return None;
    }
    let words: Vec<&str> = helper.split_whitespace().collect();
    match *words.first()? {
        STORE_NAME => Some(Native::Store { file: store_file(&words[1..]) }),
        CACHE_NAME => {
            let socket = match option_value(&words[1..], SOCKET_OPTION) {
                Some(path) => PathBuf::from(path),
                None => default_cache_socket(),
            };
            let timeout = match option_value(&words[1..], TIMEOUT_OPTION)
                .and_then(|value| value.parse().ok())
            {
                Some(timeout) => timeout,
                None => DEFAULT_CACHE_TIMEOUT_SECONDS,
            };
            Some(Native::Cache { socket, timeout })
        }
        _ => None,
    }
}

pub(crate) fn run(native: &Native, action: &str, input: &[u8]) -> Result<HelperOutput> {
    let attributes = Attributes::parse(input);
    match native {
        Native::Store { file } => store_run(file, action, &attributes),
        Native::Cache { socket, timeout } => Ok(cache_run(socket, *timeout, action, input)),
    }
}

fn option_value<'a>(args: &[&'a str], name: &str) -> Option<&'a str> {
    let prefix = format!("{name}=");
    let mut index = 0;
    while index < args.len() {
        let arg = args[index];
        if let Some(value) = arg.strip_prefix(&prefix) {
            return Some(value);
        }
        if arg == name {
            return args.get(index + 1).copied();
        }
        index += 1;
    }
    None
}

fn store_file(args: &[&str]) -> PathBuf {
    if let Some(path) = option_value(args, FILE_OPTION) {
        return PathBuf::from(path);
    }
    default_store_file()
}

fn default_store_file() -> PathBuf {
    let Some(home) = std::env::var_os("HOME") else {
        return xdg_store_file();
    };
    let legacy = PathBuf::from(home).join(DEFAULT_STORE_FILE);
    if legacy.is_file() {
        return legacy;
    }
    let xdg = xdg_store_file();
    if xdg.is_file() { xdg } else { legacy }
}

fn xdg_store_file() -> PathBuf {
    let base = match std::env::var_os("XDG_CONFIG_HOME") {
        Some(value) => PathBuf::from(value),
        None => match std::env::var_os("HOME") {
            Some(home) => PathBuf::from(home).join(".config"),
            None => PathBuf::from(".config"),
        },
    };
    base.join(XDG_STORE_SUBPATH)
}

fn default_cache_socket() -> PathBuf {
    let base = match std::env::var_os("XDG_CACHE_HOME") {
        Some(value) => PathBuf::from(value),
        None => match std::env::var_os("HOME") {
            Some(home) => PathBuf::from(home).join(".cache"),
            None => PathBuf::from(".cache"),
        },
    };
    base.join(CACHE_SOCKET_SUBPATH)
}

struct Attributes {
    protocol: Option<String>,
    host: Option<String>,
    path: Option<String>,
    username: Option<String>,
    password: Option<Vec<u8>>,
}

impl Drop for Attributes {
    fn drop(&mut self) {
        if let Some(password) = &mut self.password {
            password.fill(0);
        }
    }
}

impl Attributes {
    fn parse(input: &[u8]) -> Self {
        let mut attributes =
            Self { protocol: None, host: None, path: None, username: None, password: None };
        let Ok(text) = std::str::from_utf8(input) else {
            return attributes;
        };
        for line in text.lines().take_while(|line| !line.is_empty()) {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            match key {
                "protocol" => attributes.protocol = Some(value.to_owned()),
                "host" => attributes.host = Some(value.to_owned()),
                "path" => attributes.path = Some(value.to_owned()),
                "username" => attributes.username = Some(value.to_owned()),
                "password" => attributes.password = Some(value.as_bytes().to_vec()),
                _ => {}
            }
        }
        attributes
    }
}

fn credential_response(username: Option<&str>, password: Option<&[u8]>) -> Vec<u8> {
    let mut out = Vec::new();
    if let Some(username) = username {
        out.extend_from_slice(format!("username={username}\n").as_bytes());
    }
    if let Some(password) = password {
        out.extend_from_slice(b"password=");
        out.extend_from_slice(password);
        out.push(b'\n');
    }
    out
}

struct StoredEntry {
    protocol: String,
    username: Option<String>,
    password: Option<Vec<u8>>,
    host: String,
    path: Option<String>,
}

impl Drop for StoredEntry {
    fn drop(&mut self) {
        if let Some(password) = &mut self.password {
            password.fill(0);
        }
    }
}

impl StoredEntry {
    fn from_attributes(attributes: &Attributes) -> Option<Self> {
        Some(Self {
            protocol: attributes.protocol.clone()?,
            username: attributes.username.clone(),
            password: attributes.password.clone(),
            host: attributes.host.clone()?,
            path: attributes.path.clone(),
        })
    }

    fn matches_query(&self, attributes: &Attributes) -> bool {
        attributes.protocol.as_deref().is_none_or(|value| value == self.protocol)
            && attributes.host.as_deref().is_none_or(|value| value == self.host)
            && attributes
                .username
                .as_deref()
                .is_none_or(|value| self.username.as_deref().is_none_or(|stored| stored == value))
            && attributes
                .path
                .as_deref()
                .is_none_or(|value| self.path.as_deref().is_none_or(|stored| stored == value))
    }

    fn same_identity(&self, other: &Self) -> bool {
        self.protocol == other.protocol && self.host == other.host && self.path == other.path
    }

    fn to_line(&self) -> String {
        let mut line = format!("{}://", self.protocol);
        if let Some(username) = &self.username {
            line.push_str(&utf8_percent_encode(username, USERINFO).to_string());
            if let Some(password) = &self.password
                && let Ok(password) = std::str::from_utf8(password)
            {
                line.push(':');
                line.push_str(&utf8_percent_encode(password, USERINFO).to_string());
            }
            line.push('@');
        }
        line.push_str(&self.host);
        if let Some(path) = &self.path {
            line.push('/');
            line.push_str(path);
        }
        line
    }

    fn parse_line(line: &str) -> Option<Self> {
        let (protocol, rest) = line.split_once("://")?;
        let (userinfo, host_path) = match rest.rfind('@') {
            Some(at) => (Some(&rest[..at]), &rest[at + 1..]),
            None => (None, rest),
        };
        let (host, path) = match host_path.find('/') {
            Some(slash) => (&host_path[..slash], Some(host_path[slash + 1..].to_owned())),
            None => (host_path, None),
        };
        let (username, password) = match userinfo {
            Some(info) => match info.split_once(':') {
                Some((user, pass)) => (
                    Some(percent_decode_str(user).decode_utf8().ok()?.into_owned()),
                    Some(percent_decode_str(pass).collect::<Vec<u8>>()),
                ),
                None => (Some(percent_decode_str(info).decode_utf8().ok()?.into_owned()), None),
            },
            None => (None, None),
        };
        Some(Self {
            protocol: protocol.to_owned(),
            username,
            password,
            host: host.to_owned(),
            path,
        })
    }
}

fn io_failure(path: &Path, error: &std::io::Error) -> Error {
    Error::Validation {
        reason: format!("credential store file '{}' is unavailable: {error}", path.display()),
    }
}

fn read_store_entries(file: &Path) -> Result<Vec<StoredEntry>> {
    match std::fs::read_to_string(file) {
        Ok(contents) => Ok(contents
            .lines()
            .filter(|line| !line.is_empty())
            .filter_map(StoredEntry::parse_line)
            .collect()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(io_failure(file, &error)),
    }
}

fn write_store_entries(file: &Path, entries: &[StoredEntry]) -> Result<()> {
    let mut contents = String::new();
    for entry in entries {
        contents.push_str(&entry.to_line());
        contents.push('\n');
    }
    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent).map_err(|error| io_failure(file, &error))?;
    }
    let mut lock_path = file.as_os_str().to_owned();
    lock_path.push(LOCK_SUFFIX);
    let lock_path = PathBuf::from(lock_path);
    let mut handle = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(STORE_FILE_MODE)
        .open(&lock_path)
        .map_err(|error| io_failure(&lock_path, &error))?;
    let written = handle.write_all(contents.as_bytes()).and_then(|()| handle.sync_all());
    drop(handle);
    if let Err(error) = written {
        let _ = std::fs::remove_file(&lock_path);
        return Err(io_failure(file, &error));
    }
    std::fs::rename(&lock_path, file).map_err(|error| io_failure(file, &error))
}

fn store_run(file: &Path, action: &str, attributes: &Attributes) -> Result<HelperOutput> {
    match action {
        GET_ACTION => {
            let entries = read_store_entries(file)?;
            let found = entries.iter().find(|entry| entry.matches_query(attributes));
            let output = match found {
                Some(entry) => {
                    credential_response(entry.username.as_deref(), entry.password.as_deref())
                }
                None => Vec::new(),
            };
            Ok(Ok(output))
        }
        APPROVE_ACTION => {
            let Some(entry) = StoredEntry::from_attributes(attributes) else {
                return Ok(Ok(Vec::new()));
            };
            let mut entries = read_store_entries(file)?;
            entries.retain(|existing| !existing.same_identity(&entry));
            entries.insert(0, entry);
            write_store_entries(file, &entries)?;
            Ok(Ok(Vec::new()))
        }
        REJECT_ACTION => {
            let mut entries = read_store_entries(file)?;
            let before = entries.len();
            entries.retain(|existing| !existing.matches_query(attributes));
            if entries.len() != before {
                write_store_entries(file, &entries)?;
            }
            Ok(Ok(Vec::new()))
        }
        _ => Ok(Ok(Vec::new())),
    }
}

fn cache_run(socket: &Path, timeout: u32, action: &str, input: &[u8]) -> HelperOutput {
    let Ok(mut stream) = UnixStream::connect(socket) else {
        return Ok(Vec::new());
    };
    let mut request = format!("action={action}\ntimeout={timeout}\n").into_bytes();
    request.extend_from_slice(input);
    request.push(b'\n');
    if stream.write_all(&request).is_err() {
        return Ok(Vec::new());
    }
    if action != GET_ACTION {
        return Ok(Vec::new());
    }
    let mut output = Vec::new();
    match stream.read_to_end(&mut output) {
        Ok(_) => Ok(output),
        Err(_) => Ok(Vec::new()),
    }
}
