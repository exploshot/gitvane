use std::collections::{HashMap, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

#[cfg(unix)]
use std::os::unix::process::CommandExt;

#[cfg(unix)]
use rustix::io::Errno;
#[cfg(unix)]
use rustix::process::{Pid, Signal, kill_process_group};

use git_engine::{
    CredentialRequest, CredentialSource, GitCredential, RemoteScheme, RepositoryCredentials,
    SecretBytes,
};
use shared_errors::{Error, Result};

const GIT_PROGRAM: &str = "git";
const GIT_DIRECTORY_FLAG: &str = "-C";
const CREDENTIAL_COMMAND: &str = "credential";
const FILL_ACTION: &str = "fill";
const APPROVE_ACTION: &str = "approve";
const REJECT_ACTION: &str = "reject";
const HTTPS_PROTOCOL: &str = "https";
const MAX_HELPER_OUTPUT_BYTES: u64 = 64 * 1024;
const MAX_HELPER_INPUT_BYTES: usize = MAX_HELPER_OUTPUT_BYTES as usize + 1;
const HTTPS_DEFAULT_PORT: u16 = 443;
const STORE_TIMEOUT: Duration = Duration::from_secs(5);
const NONINTERACTIVE_FILL_TIMEOUT: Duration = Duration::from_secs(120);
const HELPER_POLL: Duration = Duration::from_millis(10);
const HELPER_OUTPUT_WAIT: Duration = Duration::from_millis(100);
const HELPER_INVALID: &str = "git credential helper returned an invalid credential";
const HELPER_OUTPUT_LIMIT: &str = "git credential helper output exceeded the limit";
const HELPER_TIMEOUT_REASON: &str = "git credential helper timed out";
const HELPER_IO: &str = "git credential helper could not be executed";
const GIT_NOT_FOUND: &str = "git executable was not found";
const HELPER_EXIT: &str = "git credential helper exited unsuccessfully";
const HELPER_STATE: &str = "git credential helper state is unavailable";
const HELPER_CANCELLED: &str = "git credential operation was cancelled";
const GIT_TERMINAL_PROMPT_ENV: &str = "GIT_TERMINAL_PROMPT";
const TERMINAL_PROMPT_DISABLED: &str = "0";
const GIT_MISSING_CREDENTIAL_EXIT: i32 = 128;
#[cfg(unix)]
const CONTROLLING_TERMINAL: &str = "/dev/tty";
const USERNAME_KEY: &str = "username";
const PASSWORD_KEY: &str = "password";
const HOST_KEY: &str = "host";
const PROTOCOL_KEY: &str = "protocol";
const URL_KEY: &str = "url";
const MAX_CACHED_CREDENTIALS: usize = 64;

struct FilledCredential {
    request_url: String,
    username: String,
    password: Vec<u8>,
    attributes: Vec<u8>,
}

struct HelperInput(Vec<u8>);

impl Drop for HelperInput {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&mut self.0);
    }
}

impl Drop for FilledCredential {
    fn drop(&mut self) {
        self.password.fill(0);
        self.attributes.fill(0);
        std::hint::black_box(&mut self.password);
        std::hint::black_box(&mut self.attributes);
    }
}

pub struct GitConfigCredentialSource {
    repository: PathBuf,
    filled: Mutex<Option<FilledCredential>>,
    cached: Mutex<CredentialCache>,
    pending: Mutex<Option<String>>,
    settlement: Mutex<()>,
    warning: Mutex<Option<String>>,
    interactive: bool,
    cancelled: Arc<AtomicBool>,
}

struct CredentialCache {
    entries: HashMap<String, GitCredential>,
    insertion_order: VecDeque<String>,
}

impl CredentialCache {
    fn new() -> Self {
        Self { entries: HashMap::new(), insertion_order: VecDeque::new() }
    }

    fn get(&self, url: &str) -> Option<&GitCredential> {
        self.entries.get(url)
    }

    fn insert(&mut self, url: String, credential: GitCredential) -> Result<()> {
        if self.entries.contains_key(&url) {
            self.remove(&url);
        }
        if self.entries.len() >= MAX_CACHED_CREDENTIALS {
            let oldest = self.insertion_order.pop_front().ok_or_else(state_error)?;
            self.entries.remove(&oldest);
        }
        self.insertion_order.push_back(url.clone());
        self.entries.insert(url, credential);
        Ok(())
    }

    fn remove(&mut self, url: &str) {
        self.entries.remove(url);
        self.insertion_order.retain(|entry| entry != url);
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.insertion_order.clear();
    }
}

pub struct CredentialOperationGuard(Arc<AtomicBool>);

impl Drop for CredentialOperationGuard {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

impl GitConfigCredentialSource {
    pub fn with_interaction(repository: PathBuf, interactive: bool) -> Self {
        Self {
            repository,
            filled: Mutex::new(None),
            cached: Mutex::new(CredentialCache::new()),
            pending: Mutex::new(None),
            settlement: Mutex::new(()),
            warning: Mutex::new(None),
            interactive,
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn operation_guard(&self) -> CredentialOperationGuard {
        CredentialOperationGuard(Arc::clone(&self.cancelled))
    }

    pub fn finish(&self, authenticated: bool) -> Result<()> {
        let _settlement = self.settlement.lock().map_err(|_| state_error())?;
        self.finish_locked(authenticated)
    }

    fn finish_locked(&self, authenticated: bool) -> Result<()> {
        if !authenticated {
            self.cached.lock().map_err(|_| state_error())?.clear();
        }
        let filled = self.filled.lock().map_err(|_| state_error())?.take();
        let Some(filled) = filled else {
            *self.pending.lock().map_err(|_| state_error())? = None;
            return Ok(());
        };
        let pending = self.pending.lock().map_err(|_| state_error())?.clone();
        if pending.as_deref() != Some(filled.request_url.as_str()) {
            return Err(state_error());
        }
        let action = if authenticated { APPROVE_ACTION } else { REJECT_ACTION };
        let mut input = filled.attributes.clone();
        input.push(b'\n');
        let result = run_helper(
            &self.repository,
            action,
            &input,
            if self.interactive { None } else { Some(STORE_TIMEOUT) },
            self.interactive,
            &self.cancelled,
        );
        input.fill(0);
        *self.pending.lock().map_err(|_| state_error())? = None;
        if let Some(mut output) = result? {
            output.fill(0);
        }
        Ok(())
    }

    pub fn record_warning(&self, error: Error) {
        match self.warning.lock() {
            Ok(mut warning) => *warning = Some(error.to_string()),
            Err(poisoned) => *poisoned.into_inner() = Some(error.to_string()),
        }
    }

    fn fill(&self, request: &CredentialRequest) -> Result<GitCredential> {
        let mut input = credential_input(request.url());
        let result = run_helper(
            &self.repository,
            FILL_ACTION,
            &input,
            if self.interactive { None } else { Some(NONINTERACTIVE_FILL_TIMEOUT) },
            self.interactive,
            &self.cancelled,
        );
        input.fill(0);
        let mut output = result?.ok_or_else(|| missing(request))?;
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
}

pub struct GitConfigCredentials;

impl RepositoryCredentials for GitConfigCredentials {
    fn for_repository(&self, repository: &Path) -> Arc<dyn CredentialSource> {
        Arc::new(GitConfigCredentialSource::with_interaction(repository.to_path_buf(), false))
    }
}

impl CredentialSource for GitConfigCredentialSource {
    fn ssh_transport(&self, _: &CredentialRequest) -> Result<git_engine::SshTransport> {
        Ok(git_engine::SshTransport::UserConfig)
    }

    fn interactive_credentials(&self) -> bool {
        self.interactive
    }

    fn authenticated(&self) {
        if let Err(error) = self.finish(true) {
            self.record_warning(error);
        }
    }

    fn rejected(&self) {
        if let Err(error) = self.finish(false) {
            self.record_warning(error);
        }
    }

    fn take_warning(&self) -> Option<String> {
        match self.warning.lock() {
            Ok(mut warning) => warning.take(),
            Err(poisoned) => poisoned.into_inner().take(),
        }
    }

    fn credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        let _settlement = self.settlement.lock().map_err(|_| state_error())?;
        let mut pending = self.pending.lock().map_err(|_| state_error())?;
        if pending
            .as_deref()
            .is_some_and(|url| url != request.url() || !request.allowed().user_pass_plaintext)
        {
            return Err(Error::Authentication {
                host: request.remote().host().to_owned(),
                username: request.username_from_url().map(str::to_owned),
            });
        }
        if request.remote().scheme() == RemoteScheme::Ssh {
            if request.allowed().ssh_agent {
                return Ok(GitCredential::SshAgent {
                    username: git_engine::ssh_login_user(request)?,
                });
            }
            if request.allowed().username {
                return Ok(GitCredential::Username {
                    username: git_engine::ssh_login_user(request)?,
                });
            }
            return Err(missing(request));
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
        let mut cached = self.cached.lock().map_err(|_| state_error())?;
        if pending.as_deref() == Some(request.url()) {
            cached.remove(request.url());
            drop(pending);
            drop(cached);
            if let Err(error) = self.finish_locked(false) {
                self.record_warning(error);
            }
            return Err(Error::Authentication {
                host: request.remote().host().to_owned(),
                username: request.username_from_url().map(str::to_owned),
            });
        }
        if let Some(credential) = cached.get(request.url()) {
            *pending = Some(request.url().to_owned());
            return Ok(credential.clone());
        }
        let credential = self.fill(request)?;
        cached.insert(request.url().to_owned(), credential.clone())?;
        *pending = Some(request.url().to_owned());
        Ok(credential)
    }
}

fn credential_input(url: &str) -> Vec<u8> {
    let mut input = format!("url={url}\n").into_bytes();
    input.push(b'\n');
    input
}

fn parse_fill(output: &[u8], request: &CredentialRequest) -> Result<FilledCredential> {
    let text = std::str::from_utf8(output).map_err(|_| invalid())?;
    let mut username = None;
    let mut password = None;
    let mut host = None;
    let mut protocol = None;
    let mut returned_url = None;
    for line in text.lines() {
        if line.is_empty() {
            return Err(invalid());
        }
        let (key, value) = line.split_once('=').ok_or_else(invalid)?;
        if key.is_empty() || key.chars().any(char::is_control) {
            return Err(invalid());
        }
        if value.chars().any(char::is_control) {
            return Err(invalid());
        }
        let slot = match key {
            USERNAME_KEY => &mut username,
            PASSWORD_KEY => &mut password,
            HOST_KEY => &mut host,
            PROTOCOL_KEY => &mut protocol,
            URL_KEY => &mut returned_url,
            _ => continue,
        };
        if slot.replace(value).is_some() {
            return Err(invalid());
        }
    }
    let username = username.filter(|value| !value.is_empty()).ok_or_else(|| missing(request))?;
    let password = password.filter(|value| !value.is_empty()).ok_or_else(|| missing(request))?;
    if protocol != Some(HTTPS_PROTOCOL) {
        return Err(invalid());
    }
    if returned_url.is_some_and(|url| url != request.url()) {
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
        request_url: request.url().to_owned(),
        username: username.to_owned(),
        password: password.as_bytes().to_vec(),
        attributes: output.to_vec(),
    })
}

fn run_helper(
    repository: &Path,
    action: &str,
    input: &[u8],
    timeout: Option<Duration>,
    interactive: bool,
    cancelled: &AtomicBool,
) -> Result<Option<Vec<u8>>> {
    if input.len() > MAX_HELPER_INPUT_BYTES {
        return Err(invalid());
    }
    let mut command = Command::new(GIT_PROGRAM);
    command
        .arg(GIT_DIRECTORY_FLAG)
        .arg(repository)
        .arg(CREDENTIAL_COMMAND)
        .arg(action)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped());
    if interactive {
        command.stderr(Stdio::inherit());
    } else {
        command.stderr(Stdio::null()).env(GIT_TERMINAL_PROMPT_ENV, TERMINAL_PROMPT_DISABLED);
    }
    #[cfg(unix)]
    let isolated_group = !interactive || std::fs::File::open(CONTROLLING_TERMINAL).is_err();
    #[cfg(unix)]
    if isolated_group {
        command.process_group(0);
    }
    #[cfg(not(unix))]
    let isolated_group = false;
    let mut child = command.spawn().map_err(|error| Error::Repo {
        operation: CREDENTIAL_COMMAND,
        path: None,
        detail: if error.kind() == std::io::ErrorKind::NotFound {
            GIT_NOT_FOUND.to_owned()
        } else {
            HELPER_IO.to_owned()
        },
    })?;
    let deadline = timeout.map(|duration| Instant::now() + duration);
    let mut stdin = child.stdin.take().ok_or_else(helper_io)?;
    let stdout = child.stdout.take().ok_or_else(helper_io)?;
    let (sender, receiver) = mpsc::channel();
    let reader = std::thread::Builder::new().spawn(move || {
        let mut output = Vec::new();
        let result = stdout.take(MAX_HELPER_OUTPUT_BYTES + 1).read_to_end(&mut output);
        sender.send(result.map(|_| output)).map_err(|_| helper_io())
    });
    let reader = match reader {
        Ok(reader) => reader,
        Err(_) => {
            terminate(&mut child, isolated_group)?;
            return Err(helper_io());
        }
    };
    let (write_sender, write_receiver) = mpsc::channel();
    let write_input = HelperInput(input.to_vec());
    let writer = std::thread::Builder::new().spawn(move || {
        let result = stdin.write_all(&write_input.0);
        write_sender.send(result).map_err(|_| helper_io())
    });
    let writer = match writer {
        Ok(writer) => writer,
        Err(_) => {
            terminate(&mut child, isolated_group)?;
            return Err(helper_io());
        }
    };
    let write_result = loop {
        match write_receiver.try_recv() {
            Ok(result) => break result,
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                terminate(&mut child, isolated_group)?;
                return Err(helper_io());
            }
        }
        if cancelled.load(Ordering::Acquire) {
            terminate(&mut child, isolated_group)?;
            return Err(Error::Validation { reason: HELPER_CANCELLED.to_owned() });
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            terminate(&mut child, isolated_group)?;
            return Err(Error::Validation { reason: HELPER_TIMEOUT_REASON.to_owned() });
        }
        std::thread::sleep(HELPER_POLL);
    };
    writer.join().map_err(|_| helper_io())??;
    if write_result.is_err() {
        terminate(&mut child, isolated_group)?;
        return Err(helper_io());
    }
    let mut early_output = None;
    let status = loop {
        if early_output.is_none() {
            match receiver.try_recv() {
                Ok(Ok(mut output)) if output.len() > MAX_HELPER_OUTPUT_BYTES as usize => {
                    output.fill(0);
                    terminate(&mut child, isolated_group)?;
                    return Err(Error::Validation { reason: HELPER_OUTPUT_LIMIT.to_owned() });
                }
                Ok(Ok(output)) => early_output = Some(output),
                Ok(Err(_)) => {
                    terminate(&mut child, isolated_group)?;
                    return Err(helper_io());
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    terminate(&mut child, isolated_group)?;
                    return Err(helper_io());
                }
            }
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(_) => {
                terminate(&mut child, isolated_group)?;
                return Err(helper_io());
            }
        }
        if cancelled.load(Ordering::Acquire) {
            terminate(&mut child, isolated_group)?;
            return Err(Error::Validation { reason: HELPER_CANCELLED.to_owned() });
        }
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            terminate(&mut child, isolated_group)?;
            return Err(Error::Validation { reason: HELPER_TIMEOUT_REASON.to_owned() });
        }
        std::thread::sleep(HELPER_POLL);
    };
    let mut output = match early_output {
        Some(output) => output,
        None => match receiver.recv_timeout(HELPER_OUTPUT_WAIT) {
            Ok(Ok(output)) => output,
            Ok(Err(_)) => return Err(helper_io()),
            Err(_) => {
                terminate(&mut child, isolated_group)?;
                return Err(helper_io());
            }
        },
    };
    reader.join().map_err(|_| helper_io())??;
    if output.len() > MAX_HELPER_OUTPUT_BYTES as usize {
        output.fill(0);
        return Err(Error::Validation { reason: HELPER_OUTPUT_LIMIT.to_owned() });
    }
    if action == FILL_ACTION && status.code() == Some(GIT_MISSING_CREDENTIAL_EXIT) {
        output.fill(0);
        return Ok(None);
    }
    if !status.success() {
        output.fill(0);
        return Err(Error::Git { operation: CREDENTIAL_COMMAND, detail: HELPER_EXIT.to_owned() });
    }
    if action == FILL_ACTION && output.is_empty() {
        return Ok(None);
    }
    Ok(Some(output))
}

fn terminate(child: &mut std::process::Child, isolated_group: bool) -> Result<()> {
    #[cfg(unix)]
    {
        if !isolated_group {
            child.kill().map_err(|_| helper_io())?;
        } else {
            let group =
                i32::try_from(child.id()).ok().and_then(Pid::from_raw).ok_or_else(helper_io)?;
            let group_kill = process_group_kill_result(kill_process_group(group, Signal::KILL));
            if group_kill.is_err() {
                child.kill().map_err(|_| helper_io())?;
            }
            child.wait().map_err(|_| helper_io())?;
            return group_kill;
        }
    }
    #[cfg(not(unix))]
    {
        let _ = isolated_group;
        child.kill().map_err(|_| helper_io())?;
    }
    child.wait().map_err(|_| helper_io())?;
    Ok(())
}

#[cfg(unix)]
pub(super) fn process_group_kill_result(result: std::result::Result<(), Errno>) -> Result<()> {
    match result {
        Ok(()) | Err(Errno::SRCH) => Ok(()),
        Err(_) => Err(helper_io()),
    }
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
