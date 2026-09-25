use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::unix::process::CommandExt;

#[cfg(unix)]
use rustix::io::Errno;
#[cfg(unix)]
use rustix::process::{kill_process_group, Pid, Signal};

use git_engine::{CredentialRequest, CredentialSource, GitCredential, RemoteScheme, SecretBytes};
use shared_errors::{Error, Result};

use crate::{KeychainCredentialSource, OsKeychain};

const GIT_PROGRAM: &str = "git";
const CREDENTIAL_COMMAND: &str = "credential";
const FILL_ACTION: &str = "fill";
const APPROVE_ACTION: &str = "approve";
const REJECT_ACTION: &str = "reject";
const HTTPS_PROTOCOL: &str = "https";
const MAX_HELPER_OUTPUT_BYTES: u64 = 64 * 1024;
const MAX_HELPER_INPUT_BYTES: usize = 4096;
const MAX_HELPER_SECRET_BYTES: usize = 2048;
const HTTPS_DEFAULT_PORT: u16 = 443;
const HELPER_TIMEOUT: Duration = Duration::from_secs(5);
const HELPER_POLL: Duration = Duration::from_millis(10);
const HELPER_OUTPUT_WAIT: Duration = Duration::from_millis(100);
const HELPER_INVALID: &str = "git credential helper returned an invalid credential";
const HELPER_OUTPUT_LIMIT: &str = "git credential helper output exceeded the limit";
const HELPER_TIMEOUT_REASON: &str = "git credential helper timed out";
const HELPER_IO: &str = "git credential helper could not be executed";
const HELPER_STATE: &str = "git credential helper state is unavailable";
const SSH_USER_ENV: &str = "USER";
const HOME_ENV: &str = "HOME";
const SSH_KEY_NAMES: [&str; 3] = ["id_ed25519", "id_ecdsa", "id_rsa"];

struct FilledCredential {
    url: String,
    username: String,
    password: Vec<u8>,
}

impl Drop for FilledCredential {
    fn drop(&mut self) {
        self.password.fill(0);
        std::hint::black_box(&mut self.password);
    }
}

pub struct GitConfigCredentialSource {
    repository: PathBuf,
    filled: Mutex<Option<FilledCredential>>,
    keychain_attempted: Mutex<bool>,
    ssh_attempts: Mutex<usize>,
}

impl GitConfigCredentialSource {
    pub fn new(repository: PathBuf) -> Self {
        Self {
            repository,
            filled: Mutex::new(None),
            keychain_attempted: Mutex::new(false),
            ssh_attempts: Mutex::new(0),
        }
    }

    pub fn finish(&self, authenticated: Option<bool>) -> Result<()> {
        let filled = self.filled.lock().map_err(|_| state_error())?.take();
        let Some(filled) = filled else {
            return Ok(());
        };
        let Some(authenticated) = authenticated else {
            return Ok(());
        };
        let action = if authenticated { APPROVE_ACTION } else { REJECT_ACTION };
        let mut input = credential_input(&filled.url, Some(&filled));
        let result = run_helper(&self.repository, action, &input);
        input.fill(0);
        let mut output = result?;
        output.fill(0);
        Ok(())
    }

    fn fill(&self, request: &CredentialRequest) -> Result<GitCredential> {
        let mut input = credential_input(request.url(), None);
        let result = run_helper(&self.repository, FILL_ACTION, &input);
        input.fill(0);
        let mut output = result.map_err(|error| match error {
            Error::Validation { reason } if reason == HELPER_IO => missing(request),
            other => other,
        })?;
        let parsed = parse_fill(&output, request);
        output.fill(0);
        let filled = parsed?;
        let credential = GitCredential::UserPassPlaintext {
            username: filled.username.clone(),
            secret: SecretBytes::from(filled.password.clone()),
        };
        *self.filled.lock().map_err(|_| state_error())? = Some(filled);
        Ok(credential)
    }

    fn ssh(&self, request: &CredentialRequest) -> Result<GitCredential> {
        let username = match request.username_from_url() {
            Some(username) => username.to_owned(),
            None => std::env::var(SSH_USER_ENV).map_err(|_| missing(request))?,
        };
        if request.allowed().username && !request.allowed().ssh_agent {
            return Ok(GitCredential::Username { username });
        }
        if !request.allowed().ssh_agent {
            return Err(missing(request));
        }
        let mut attempts = self.ssh_attempts.lock().map_err(|_| state_error())?;
        let attempt = *attempts;
        *attempts += 1;
        if attempt == 0 {
            return Ok(GitCredential::SshAgent { username });
        }
        let home = std::env::var_os(HOME_ENV).ok_or_else(|| missing(request))?;
        let private_key = SSH_KEY_NAMES
            .iter()
            .map(|name| PathBuf::from(&home).join(".ssh").join(name))
            .filter(|path| path.is_file())
            .nth(attempt - 1)
            .ok_or_else(|| missing(request))?;
        Ok(GitCredential::SshKey { username, public_key: None, private_key, passphrase: None })
    }
}

impl CredentialSource for GitConfigCredentialSource {
    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        if request.remote().scheme() == RemoteScheme::Ssh {
            return self.ssh(request);
        }
        if !request.allowed().user_pass_plaintext {
            if request.allowed().username {
                return match request.username_from_url() {
                    Some(username) => Ok(GitCredential::Username { username: username.to_owned() }),
                    None => Err(missing(request)),
                };
            }
            return Err(missing(request));
        }
        let use_keychain = {
            let mut attempted = self.keychain_attempted.lock().map_err(|_| state_error())?;
            let first = !*attempted;
            *attempted = true;
            first
        };
        if use_keychain {
            match KeychainCredentialSource::new(request, OsKeychain).credential(request) {
                Ok(credential) => return Ok(credential),
                Err(Error::MissingCredential { .. } | Error::Authentication { .. }) => {
                    return self.fill(request)
                }
                Err(error) => return Err(error),
            }
        }
        self.fill(request)
    }
}

fn credential_input(url: &str, filled: Option<&FilledCredential>) -> Vec<u8> {
    let mut input = format!("url={url}\n").into_bytes();
    if let Some(filled) = filled {
        input.extend_from_slice(format!("username={}\npassword=", filled.username).as_bytes());
        input.extend_from_slice(&filled.password);
        input.push(b'\n');
    }
    input.push(b'\n');
    input
}

fn parse_fill(output: &[u8], request: &CredentialRequest) -> Result<FilledCredential> {
    let text = std::str::from_utf8(output).map_err(|_| invalid())?;
    let mut username = None;
    let mut password = None;
    let mut host = None;
    let mut protocol = None;
    for line in text.lines().take_while(|line| !line.is_empty()) {
        let (key, value) = line.split_once('=').ok_or_else(invalid)?;
        if value.chars().any(char::is_control) {
            return Err(invalid());
        }
        let slot = match key {
            "username" => &mut username,
            "password" => &mut password,
            "host" => &mut host,
            "protocol" => &mut protocol,
            _ => continue,
        };
        if slot.replace(value).is_some() {
            return Err(invalid());
        }
    }
    let username = username.filter(|value| !value.is_empty()).ok_or_else(invalid)?;
    let password = password
        .filter(|value| !value.is_empty() && value.len() <= MAX_HELPER_SECRET_BYTES)
        .ok_or_else(invalid)?;
    if protocol != Some(HTTPS_PROTOCOL) {
        return Err(invalid());
    }
    let authority = request
        .url()
        .split_once("://")
        .and_then(|(_, remainder)| remainder.split('/').next())
        .and_then(|value| value.rsplit('@').next())
        .ok_or_else(invalid)?;
    let host_matches = host.is_some_and(|value| {
        value.eq_ignore_ascii_case(authority)
            || (request.remote().port() == HTTPS_DEFAULT_PORT
                && value.eq_ignore_ascii_case(request.remote().host()))
    });
    if !host_matches || request.username_from_url().is_some_and(|expected| expected != username) {
        return Err(invalid());
    }
    Ok(FilledCredential {
        url: request.url().to_owned(),
        username: username.to_owned(),
        password: password.as_bytes().to_vec(),
    })
}

fn run_helper(repository: &Path, action: &str, input: &[u8]) -> Result<Vec<u8>> {
    if input.len() > MAX_HELPER_INPUT_BYTES {
        return Err(invalid());
    }
    let mut command = Command::new(GIT_PROGRAM);
    command
        .arg("-C")
        .arg(repository)
        .arg(CREDENTIAL_COMMAND)
        .arg(action)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn().map_err(|_| helper_io())?;
    let mut stdin = child.stdin.take().ok_or_else(helper_io)?;
    if stdin.write_all(input).is_err() {
        terminate(&mut child)?;
        return Err(helper_io());
    }
    drop(stdin);
    let stdout = child.stdout.take().ok_or_else(helper_io)?;
    let (sender, receiver) = mpsc::channel();
    let reader = std::thread::Builder::new().spawn(move || {
        let mut output = Vec::new();
        let result = stdout.take(MAX_HELPER_OUTPUT_BYTES + 1).read_to_end(&mut output);
        let _ = sender.send(result.map(|_| output));
    });
    let reader = match reader {
        Ok(reader) => reader,
        Err(_) => {
            terminate(&mut child)?;
            return Err(helper_io());
        }
    };
    let deadline = Instant::now() + HELPER_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(_) => {
                terminate(&mut child)?;
                return Err(helper_io());
            }
        }
        if Instant::now() >= deadline {
            terminate(&mut child)?;
            return Err(Error::Validation { reason: HELPER_TIMEOUT_REASON.to_owned() });
        }
        std::thread::sleep(HELPER_POLL);
    };
    let mut output = match receiver.recv_timeout(HELPER_OUTPUT_WAIT) {
        Ok(Ok(output)) => output,
        Ok(Err(_)) => return Err(helper_io()),
        Err(_) => {
            terminate(&mut child)?;
            return Err(helper_io());
        }
    };
    reader.join().map_err(|_| helper_io())?;
    if output.len() > MAX_HELPER_OUTPUT_BYTES as usize {
        output.fill(0);
        return Err(Error::Validation { reason: HELPER_OUTPUT_LIMIT.to_owned() });
    }
    if !status.success() {
        output.fill(0);
        return Err(helper_io());
    }
    Ok(output)
}

fn terminate(child: &mut std::process::Child) -> Result<()> {
    #[cfg(unix)]
    {
        let group = i32::try_from(child.id()).ok().and_then(Pid::from_raw).ok_or_else(helper_io)?;
        match kill_process_group(group, Signal::KILL) {
            Ok(()) | Err(Errno::SRCH) => {}
            Err(_) => child.kill().map_err(|_| helper_io())?,
        }
    }
    #[cfg(not(unix))]
    child.kill().map_err(|_| helper_io())?;
    child.wait().map_err(|_| helper_io())?;
    Ok(())
}

fn missing(request: &CredentialRequest) -> Error {
    Error::MissingCredential {
        host: request.remote().host().to_owned(),
        username: request.username_from_url().map(str::to_owned),
    }
}

fn invalid() -> Error {
    Error::Validation { reason: HELPER_INVALID.to_owned() }
}

fn helper_io() -> Error {
    Error::Validation { reason: HELPER_IO.to_owned() }
}

fn state_error() -> Error {
    Error::Validation { reason: HELPER_STATE.to_owned() }
}
