use agents::{ChildCaptureError, ChildCaptureOptions, capture_child};
use shared_types::automatic_fetch::AutomaticFetchChoice;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::{OsStr, OsString};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[cfg(unix)]
use std::os::unix::process::CommandExt;

#[cfg(unix)]
use rustix::io::Errno;
#[cfg(unix)]
use rustix::process::{Pid, Signal, kill_process_group};

use git_engine::{
    CredentialConfig, CredentialRequest, CredentialSource, GitCredential, RemoteScheme,
    RepositoryCredentials, RepositoryHelpers, SecretBytes, credential_config,
};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use shared_errors::{CredentialHelperFailure, Error, Result};

use crate::credential_helper::{
    CONTROLLING_TERMINAL, ask_terminal, first_line, helper_command, helper_name, split_command,
};
use crate::native_credential_helper::{self, Native};

pub(crate) const FILL_ACTION: &str = "get";
pub(crate) const APPROVE_ACTION: &str = "store";
pub(crate) const REJECT_ACTION: &str = "erase";
const HTTP_PROTOCOL: &str = "http";
const HTTPS_PROTOCOL: &str = "https";
const MAX_HELPER_OUTPUT_BYTES: u64 = 64 * 1024;
const HTTP_DEFAULT_PORT: u16 = 80;
const HTTPS_DEFAULT_PORT: u16 = 443;
const STORE_TIMEOUT: Duration = Duration::from_secs(5);
const NONINTERACTIVE_FILL_TIMEOUT: Duration = Duration::from_secs(120);
const UNATTENDED_FILL_TIMEOUT: Duration = Duration::from_secs(15);
const SHELL_NOT_STARTED: [i32; 2] = [126, 127];
const HELPER_OUTPUT_WAIT: Duration = Duration::from_millis(100);
const HELPER_INVALID: &str = "git credential helper returned an invalid credential";
const HELPER_OUTPUT_LIMIT: &str = "git credential helper output exceeded the limit";
const HELPER_IO: &str = "git credential helper could not be executed";
const HELPER_STATE: &str = "git credential helper state is unavailable";
const HELPER_CANCELLED: &str = "git credential operation was cancelled";
const GIT_TERMINAL_PROMPT_ENV: &str = "GIT_TERMINAL_PROMPT";
const TERMINAL_PROMPT_DISABLED: &str = "0";
const DISABLED_VALUES: [&str; 5] = [TERMINAL_PROMPT_DISABLED, "false", "no", "off", ""];
const ASK_PROGRAM_VARIABLE: &str = "GIT_ASKPASS";
const FALLBACK_ASK_PROGRAM_VARIABLE: &str = "SSH_ASKPASS";
pub(crate) const USERNAME_KEY: &str = "username";
pub(crate) const PASSWORD_KEY: &str = "password";
pub(crate) const HOST_KEY: &str = "host";
pub(crate) const PROTOCOL_KEY: &str = "protocol";
const ATTRIBUTE_MARKS_LENGTH: usize = b"=\n".len();
const URL_KEY: &str = "url";
pub(crate) const PATH_KEY: &str = "path";
pub(crate) const EXPIRY_KEY: &str = "password_expiry_utc";
pub(crate) const REFRESH_TOKEN_KEY: &str = "oauth_refresh_token";
const QUIT_KEY: &str = "quit";
const QUIT_VALUES: [&str; 2] = ["1", "true"];
const SCHEME_SEPARATOR: &str = "://";
const PATH_SEPARATOR: char = '/';
const USERINFO_SEPARATOR: char = '@';
const MAX_CACHED_CREDENTIALS: usize = 64;

struct Login {
    protocol: &'static str,
    default_port: u16,
    host: String,
    path: Option<String>,
    username: Option<String>,
    password: Option<Vec<u8>>,
    expiry: Option<String>,
    refresh_token: Option<Vec<u8>>,
    quit: bool,
}

impl Drop for Login {
    fn drop(&mut self) {
        for secret in [&mut self.password, &mut self.refresh_token].into_iter().flatten() {
            secret.fill(0);
            std::hint::black_box(secret);
        }
    }
}

impl Login {
    fn new(request: &CredentialRequest, config: &CredentialConfig) -> Result<Self> {
        let (authority, path) = address(request)?;
        let path = match path {
            Some(path) if config.use_http_path => {
                let path = percent_encoding::percent_decode_str(path)
                    .decode_utf8()
                    .map_err(|_| invalid())?;
                if path.chars().any(char::is_control) {
                    return Err(invalid());
                }
                Some(path.trim_end_matches(PATH_SEPARATOR).to_owned())
            }
            _ => None,
        };
        let username = match request.username_from_url() {
            Some(username) => Some(username.to_owned()),
            None => config.username.clone(),
        };
        if username.as_ref().is_some_and(|username| username.chars().any(char::is_control)) {
            return Err(invalid());
        }
        let (protocol, default_port) = match request.remote().scheme() {
            RemoteScheme::Http => (HTTP_PROTOCOL, HTTP_DEFAULT_PORT),
            RemoteScheme::Https | RemoteScheme::Ssh => (HTTPS_PROTOCOL, HTTPS_DEFAULT_PORT),
        };
        Ok(Self {
            protocol,
            default_port,
            host: authority.to_owned(),
            path,
            username,
            password: None,
            expiry: None,
            refresh_token: None,
            quit: false,
        })
    }

    fn is_complete(&self) -> bool {
        self.username.is_some() && self.password.is_some()
    }

    fn attributes(&self) -> Vec<u8> {
        attribute_lines(&[
            (PROTOCOL_KEY, Some(self.protocol.as_bytes())),
            (HOST_KEY, Some(self.host.as_bytes())),
            (PATH_KEY, self.path.as_deref().map(str::as_bytes)),
            (USERNAME_KEY, self.username.as_deref().map(str::as_bytes)),
            (PASSWORD_KEY, self.password.as_deref()),
            (EXPIRY_KEY, self.expiry.as_deref().map(str::as_bytes)),
            (REFRESH_TOKEN_KEY, self.refresh_token.as_deref()),
        ])
    }

    fn read(&mut self, output: &[u8], request: &CredentialRequest) -> Result<()> {
        let text = std::str::from_utf8(output).map_err(|_| invalid())?;
        for line in text.lines().take_while(|line| !line.is_empty()) {
            let (key, value) = line.split_once('=').ok_or_else(invalid)?;
            if value.chars().any(char::is_control) {
                return Err(invalid());
            }
            match key {
                PROTOCOL_KEY if value != self.protocol => return Err(invalid()),
                HOST_KEY if !self.serves(value, request) => return Err(invalid()),
                URL_KEY if value != request.url() => return Err(invalid()),
                USERNAME_KEY if value.is_empty() => {}
                USERNAME_KEY => {
                    if request.username_from_url().is_some_and(|expected| expected != value) {
                        return Err(invalid());
                    }
                    self.username = Some(value.to_owned());
                }
                PASSWORD_KEY if !value.is_empty() => self.password = Some(value.into()),
                EXPIRY_KEY => self.expiry = Some(value.to_owned()),
                REFRESH_TOKEN_KEY => self.refresh_token = Some(value.into()),
                QUIT_KEY => self.quit = QUIT_VALUES.contains(&value),
                _ => {}
            }
        }
        self.drop_expired_password()
    }

    fn serves(&self, host: &str, request: &CredentialRequest) -> bool {
        host.eq_ignore_ascii_case(&self.host)
            || (request.remote().port() == self.default_port
                && host.eq_ignore_ascii_case(request.remote().host()))
    }

    fn drop_expired_password(&mut self) -> Result<()> {
        let Some(expiry) = &self.expiry else { return Ok(()) };
        let expiry = Duration::from_secs(expiry.parse().map_err(|_| invalid())?);
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| invalid())?;
        if expiry <= now {
            self.password = None;
            self.expiry = None;
        }
        Ok(())
    }
}

pub(crate) fn attribute_lines(attributes: &[(&str, Option<&[u8]>)]) -> Vec<u8> {
    let length = |(key, value): &(&str, Option<&[u8]>)| {
        value.map_or(0, |value| key.len() + value.len() + ATTRIBUTE_MARKS_LENGTH)
    };
    let mut lines = Vec::with_capacity(attributes.iter().map(length).sum());
    for (key, value) in attributes {
        if let Some(value) = value {
            lines.extend_from_slice(key.as_bytes());
            lines.push(b'=');
            lines.extend_from_slice(value);
            lines.push(b'\n');
        }
    }
    lines
}

fn address(request: &CredentialRequest) -> Result<(&str, Option<&str>)> {
    let (_, remainder) = request.url().split_once(SCHEME_SEPARATOR).ok_or_else(invalid)?;
    let (authority, path) = match remainder.split_once(PATH_SEPARATOR) {
        Some((authority, path)) => (authority, Some(path)),
        None => (remainder, None),
    };
    Ok(match authority.rsplit_once(USERINFO_SEPARATOR) {
        Some((_, host)) => (host, path),
        None => (authority, path),
    })
}

struct FilledCredential {
    request_url: String,
    login: Login,
    helpers: Vec<String>,
}

pub struct GitConfigCredentialSource {
    repository: PathBuf,
    filled: Mutex<Option<FilledCredential>>,
    cached: Mutex<CredentialCache>,
    pending: Mutex<Option<String>>,
    settlement: Mutex<()>,
    warning: Mutex<Option<String>>,
    interactive: bool,
    unattended: bool,
    fetch_choices: BTreeMap<String, AutomaticFetchChoice>,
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
            unattended: false,
            fetch_choices: BTreeMap::new(),
            cancelled: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn unattended(
        repository: PathBuf,
        fetch_choices: BTreeMap<String, AutomaticFetchChoice>,
    ) -> Self {
        Self { unattended: true, fetch_choices, ..Self::with_interaction(repository, false) }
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
        let Some(filled) = filled.filter(|_| !self.unattended) else {
            *self.pending.lock().map_err(|_| state_error())? = None;
            return Ok(());
        };
        let pending = self.pending.lock().map_err(|_| state_error())?.clone();
        if pending.as_deref() != Some(filled.request_url.as_str()) {
            return Err(state_error());
        }
        let action = if authenticated { APPROVE_ACTION } else { REJECT_ACTION };
        let limit = (!self.interactive).then_some(STORE_TIMEOUT);
        let mut attributes = filled.login.attributes();
        let mut settled = Ok(());
        for helper in &filled.helpers {
            match self.run_helper(helper, action, &attributes, limit) {
                Ok(Err(CredentialHelperFailure::TimedOut)) => {
                    settled = Err(Error::CredentialHelper {
                        host: filled.login.host.clone(),
                        helper: helper_name(helper),
                        failure: CredentialHelperFailure::TimedOut,
                    });
                }
                Ok(_) => {}
                Err(error) => {
                    settled = Err(error);
                    break;
                }
            }
        }
        attributes.fill(0);
        *self.pending.lock().map_err(|_| state_error())? = None;
        settled
    }

    fn run_helper(
        &self,
        helper: &str,
        action: &str,
        input: &[u8],
        timeout: Option<Duration>,
    ) -> Result<HelperOutput> {
        let Some((native, options)) = native_credential_helper::recognised(helper) else {
            return self.run_configured(helper, action, input, timeout);
        };
        if native == Native::Store {
            return self.run_native(native, options, action, input, timeout);
        }
        let answer = self.run_configured(helper, action, input, timeout)?;
        let is_final = match (action, &answer) {
            (REJECT_ACTION, _) => false,
            (_, Err(failure)) => *failure == CredentialHelperFailure::TimedOut,
            (_, Ok(output)) => action == APPROVE_ACTION || !output.is_empty(),
        };
        if is_final {
            return Ok(answer);
        }
        let remembered = self.run_native(native, options, action, input, timeout)?;
        let is_empty = remembered.as_ref().is_ok_and(Vec::is_empty);
        let failed = matches!(
            answer,
            Err(CredentialHelperFailure::Failed | CredentialHelperFailure::TimedOut)
        );
        Ok(if failed && is_empty { answer } else { remembered })
    }

    fn run_native(
        &self,
        native: Native,
        options: &str,
        action: &str,
        input: &[u8],
        timeout: Option<Duration>,
    ) -> Result<HelperOutput> {
        let words = match self.run_program(&mut split_command(options, action), &[], timeout)? {
            Ok(words) => words,
            Err(failure) => return Ok(Err(failure)),
        };
        match native.run(&words, &self.repository, action, input, timeout, &self.cancelled) {
            Ok(output) => Ok(Ok(output)),
            Err(_) if self.cancelled.load(Ordering::Acquire) => Err(cancelled()),
            Err(error) if error.kind() == ErrorKind::TimedOut => {
                Ok(Err(CredentialHelperFailure::TimedOut))
            }
            Err(_) => Ok(Err(CredentialHelperFailure::Failed)),
        }
    }

    fn run_configured(
        &self,
        helper: &str,
        action: &str,
        input: &[u8],
        timeout: Option<Duration>,
    ) -> Result<HelperOutput> {
        let Some(mut command) = helper_command(helper, action) else {
            return Ok(Err(CredentialHelperFailure::NotFound));
        };
        if action == FILL_ACTION {
            command.stdout(Stdio::piped());
        } else {
            command.stdout(Stdio::null());
        }
        self.run_program(&mut command, input, timeout)
    }

    fn run_program(
        &self,
        command: &mut Command,
        input: &[u8],
        timeout: Option<Duration>,
    ) -> Result<HelperOutput> {
        command.stdin(prepared_input(input)?).current_dir(&self.repository);
        if self.interactive {
            command.stderr(Stdio::inherit());
        } else {
            command.stderr(Stdio::null()).env(GIT_TERMINAL_PROMPT_ENV, TERMINAL_PROMPT_DISABLED);
        }
        if self.unattended {
            command.envs(shared_types::automatic_fetch::UNATTENDED_ENVIRONMENT);
        }
        #[cfg(unix)]
        let isolated_group =
            !self.interactive || std::fs::File::open(CONTROLLING_TERMINAL).is_err();
        #[cfg(unix)]
        if isolated_group {
            command.process_group(0);
        }
        #[cfg(not(unix))]
        let isolated_group = false;
        let Ok(mut child) = command.spawn() else {
            return Ok(Err(CredentialHelperFailure::NotStarted));
        };
        command.stdin(Stdio::null());
        let captured = capture_child(
            &mut child,
            ChildCaptureOptions {
                input: None,
                max_output_bytes: MAX_HELPER_OUTPUT_BYTES as usize,
                truncate: false,
                timeout,
                drain_timeout: HELPER_OUTPUT_WAIT,
                cancelled: Some(&self.cancelled),
            },
        );
        let mut capture = match captured {
            Ok(capture) => capture,
            Err(error) => {
                terminate(&mut child, isolated_group)?;
                return match error {
                    ChildCaptureError::Cancelled => Err(cancelled()),
                    ChildCaptureError::TimedOut => Ok(Err(CredentialHelperFailure::TimedOut)),
                    ChildCaptureError::OutputLimit => {
                        Err(Error::Validation { reason: HELPER_OUTPUT_LIMIT.to_owned() })
                    }
                    ChildCaptureError::DrainExpired | ChildCaptureError::Io(_) => {
                        Ok(Err(CredentialHelperFailure::Failed))
                    }
                };
            }
        };
        let mut output = std::mem::take(&mut capture.stdout.bytes);
        if !capture.status.success() {
            output.fill(0);
            return Ok(Err(match capture.status.code() {
                Some(code) if SHELL_NOT_STARTED.contains(&code) => {
                    CredentialHelperFailure::NotStarted
                }
                _ => CredentialHelperFailure::Failed,
            }));
        }
        Ok(Ok(output))
    }

    pub fn record_warning(&self, error: Error) {
        match self.warning.lock() {
            Ok(mut warning) => *warning = Some(error.to_string()),
            Err(poisoned) => *poisoned.into_inner() = Some(error.to_string()),
        }
    }

    fn fill(&self, request: &CredentialRequest, ask: bool) -> Result<GitCredential> {
        let admitted =
            if self.unattended { RepositoryHelpers::Ignored } else { RepositoryHelpers::Admitted };
        let config = credential_config(&self.repository, request.url(), admitted)?;
        let mut login = Login::new(request, &config)?;
        let limit =
            if self.unattended { UNATTENDED_FILL_TIMEOUT } else { NONINTERACTIVE_FILL_TIMEOUT };
        let started = Instant::now();
        let mut failed = None;
        for helper in &config.helpers {
            let mut input = login.attributes();
            let remaining = (!self.interactive).then(|| limit.saturating_sub(started.elapsed()));
            let answer = self.run_helper(helper, FILL_ACTION, &input, remaining);
            input.fill(0);
            match answer? {
                Ok(mut output) => {
                    let read = login.read(&output, request);
                    output.fill(0);
                    read?;
                }
                Err(failure) => failed = failed.or_else(|| Some((helper_name(helper), failure))),
            }
            if login.is_complete() || login.quit {
                break;
            }
        }
        if !login.is_complete() && !login.quit && ask {
            self.ask_person(&mut login, config.ask_program.as_deref())?;
        }
        let (Some(username), Some(password)) = (&login.username, &login.password) else {
            return Err(match failed {
                Some((helper, failure))
                    if !(self.unattended && failure == CredentialHelperFailure::TimedOut) =>
                {
                    Error::CredentialHelper {
                        host: request.remote().host().to_owned(),
                        helper,
                        failure,
                    }
                }
                _ => missing(request),
            });
        };
        let credential = GitCredential::UserPassPlaintext {
            username: username.clone(),
            secret: SecretBytes::from(password.clone()),
        };
        *self.filled.lock().map_err(|_| state_error())? = Some(FilledCredential {
            request_url: request.url().to_owned(),
            login,
            helpers: config.helpers,
        });
        Ok(credential)
    }

    fn ask_person(&self, login: &mut Login, configured: Option<&str>) -> Result<()> {
        let program = [
            std::env::var_os(ASK_PROGRAM_VARIABLE),
            configured.map(OsString::from),
            std::env::var_os(FALLBACK_ASK_PROGRAM_VARIABLE),
        ]
        .into_iter()
        .flatten()
        .find(|program| !program.is_empty());
        let (protocol, host) = (login.protocol, &login.host);
        let username = match &login.username {
            Some(username) => username.clone(),
            None => {
                let prompt = format!("Username for '{protocol}{SCHEME_SEPARATOR}{host}': ");
                let Some(answer) = self.ask(&prompt, false, program.as_deref())? else {
                    return Ok(());
                };
                String::from_utf8(answer).map_err(|_| invalid())?
            }
        };
        let prompt = format!("Password for '{protocol}{SCHEME_SEPARATOR}{username}@{host}': ");
        login.password = self.ask(&prompt, true, program.as_deref())?;
        login.username = Some(username);
        Ok(())
    }

    fn ask(&self, prompt: &str, hidden: bool, program: Option<&OsStr>) -> Result<Option<Vec<u8>>> {
        if let Some(program) = program {
            let limit = (!self.interactive).then_some(NONINTERACTIVE_FILL_TIMEOUT);
            let mut command = shared_types::child_environment::command(program);
            command.arg(prompt).stdout(Stdio::piped());
            if let Ok(mut output) = self.run_program(&mut command, &[], limit)? {
                let answer = first_line(&output).to_vec();
                output.fill(0);
                return Ok(Some(answer).filter(|answer| !answer.is_empty()));
            }
        }
        if !self.interactive || terminal_prompt_disabled() {
            return Ok(None);
        }
        let answer = ask_terminal(prompt, hidden, &self.cancelled).map_err(|_| helper_io())?;
        Ok(Some(answer).filter(|answer| !answer.is_empty()))
    }
}

fn terminal_prompt_disabled() -> bool {
    std::env::var(GIT_TERMINAL_PROMPT_ENV)
        .is_ok_and(|value| DISABLED_VALUES.iter().any(|name| value.eq_ignore_ascii_case(name)))
}

pub struct GitConfigCredentials;

impl RepositoryCredentials for GitConfigCredentials {
    fn for_repository(
        &self,
        repository: &Path,
        cancelled: Arc<AtomicBool>,
    ) -> Arc<dyn CredentialSource> {
        let source = GitConfigCredentialSource::with_interaction(repository.to_path_buf(), false);
        Arc::new(GitConfigCredentialSource { cancelled, ..source })
    }
}

impl CredentialSource for GitConfigCredentialSource {
    fn unattended(&self) -> bool {
        self.unattended
    }

    fn automatic_fetch_choice(&self, remote_name: &str) -> Option<AutomaticFetchChoice> {
        self.fetch_choices.get(remote_name).cloned()
    }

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
        self.answer(request, !self.unattended)
    }

    fn stored_credential(&self, request: &CredentialRequest) -> Result<GitCredential> {
        self.answer(request, false)
    }
}

impl GitConfigCredentialSource {
    fn answer(&self, request: &CredentialRequest, ask: bool) -> Result<GitCredential> {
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
        let credential = self.fill(request, ask)?;
        cached.insert(request.url().to_owned(), credential.clone())?;
        *pending = Some(request.url().to_owned());
        Ok(credential)
    }
}

type HelperOutput = std::result::Result<Vec<u8>, CredentialHelperFailure>;

fn prepared_input(input: &[u8]) -> Result<Stdio> {
    let (reader, mut writer) = std::io::pipe().map_err(|_| helper_io())?;
    fcntl_getfl(&writer)
        .and_then(|flags| fcntl_setfl(&writer, flags | OFlags::NONBLOCK))
        .map_err(|_| helper_io())?;
    writer.write_all(input).map_err(|_| helper_io())?;
    Ok(reader.into())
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
pub fn process_group_kill_result(result: std::result::Result<(), Errno>) -> Result<()> {
    match result {
        Ok(()) | Err(Errno::SRCH) => Ok(()),
        Err(_) => Err(helper_io()),
    }
}

pub(crate) fn missing(request: &CredentialRequest) -> Error {
    Error::MissingCredential {
        host: request.remote().host().to_owned(),
        username: request.username_from_url().map(str::to_owned),
    }
}

fn invalid() -> Error {
    Error::Validation { reason: HELPER_INVALID.to_owned() }
}

fn cancelled() -> Error {
    Error::Validation { reason: HELPER_CANCELLED.to_owned() }
}

fn helper_io() -> Error {
    Error::Validation { reason: HELPER_IO.to_owned() }
}

fn state_error() -> Error {
    Error::Validation { reason: HELPER_STATE.to_owned() }
}
