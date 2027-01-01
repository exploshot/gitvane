use std::cell::RefCell;
use std::ffi::{CString, OsStr, OsString};
use std::io::{Read, Seek};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::PathBuf;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

use git2::{Config, Repository, SshExec, SshExecMonitor};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, kill_process_group};
use sha2::{Digest, Sha256};
use shared_errors::{
    AutomaticFetchQuestion, AutomaticFetchRefusal, Error, SSH_HOST_KEY_OPERATION, TransportCause,
};
use shared_types::automatic_fetch::{AutomaticFetchChoice, UNATTENDED_ENVIRONMENT};

use super::TransportCheckpointPhase;
use super::remote_urls::{NO_SUCH_REMOTE, REPOSITORY_ENVIRONMENT};
use super::ssh_identity::{
    SshConfig, agent_available, command_timeout, host_and_port, offered_keys, prepare,
    repository_directory, ssh_config, ssh_url_options,
};
use crate::GitEnvironmentPolicy;
use crate::capped_output::read_capped_output;
use crate::credentials::{
    AllowedCredentialKinds, CredentialRequest, CredentialSource, IPV6_LITERAL_OPEN, PORT_SEPARATOR,
    RemoteIdentity, RemoteIntent, SCHEME_SEPARATOR, SshTransport, USERINFO_SEPARATOR, up_to,
};
use crate::git_environment::{inherited_config_variables, optional_config};
use crate::remotes::unattended_fetch_refusal;

#[path = "ssh_session/terminal_foreground.rs"]
mod terminal_foreground;
#[path = "ssh_session/terminal_resume.rs"]
mod terminal_resume;

use terminal_foreground::{TerminalForeground, child_exited, suspend_background_job};
use terminal_resume::{
    ChildResume, child_stopped, resume_late_terminal_stops, resume_terminal_access_stop,
};

const SSH: &str = "ssh";
const SHELL: &str = "sh";
const SHELL_COMMAND_FLAG: &str = "-c";
const SHELL_ARGUMENTS: &str = " \"$@\"";
const UNATTENDED_SSH_OPTIONS: &str =
    " -o BatchMode=yes -o StrictHostKeyChecking=yes -o PKCS11Provider=none -o ControlPath=none";
const SSH_BATCH_COMMAND: &str = "ssh -o BatchMode=yes";
const GIT_SSH_COMMAND: &str = "GIT_SSH_COMMAND";
const GIT_SSH: &str = "GIT_SSH";
const CORE_SSH_COMMAND: &str = "core.sshCommand";
const SSH_AGENT_VARIABLE: &str = "SSH_AUTH_SOCK";
const GIT_TERMINAL_PROMPT: &str = "GIT_TERMINAL_PROMPT";
const PROMPT_DISABLED: &str = "0";
const REMOTE_CONFIG_PREFIX: &str = "remote.";
const UPLOAD_PACK_CONFIG_SUFFIX: &str = ".uploadpack";
const RECEIVE_PACK_CONFIG_SUFFIX: &str = ".receivepack";
const STDERR_LIMIT: usize = 8192;
const PORT_FLAG: &str = "-p";
const PATH_SEPARATOR: char = '/';
const OPTION_PREFIX: char = '-';
const POLL_INTERVAL: Duration = Duration::from_millis(20);
const OUTPUT_DRAIN: Duration = Duration::from_secs(5);
const COMMAND_NOT_FOUND_EXIT: i32 = 127;
const SSH_TRANSPORT_FAILED: &str = "SSH transport command failed";
const TRANSPORT_PROGRAM_MISSING: &str = "the ssh program was not found; install OpenSSH";
const SSH_COMMAND_TIMEOUT: &str = "SSH transport command timed out";
const SSH_COMMAND_CANCELLED: &str = "SSH transport command cancelled";
const SSH_COMMAND_STOPPED: &str = "SSH transport command stopped";
const SSH_SETTING_INVALID: &str = "SSH transport setting contains a null byte";
const AUTHENTICATION_DENIED: &str = "permission denied";
const PUBLIC_KEY_DENIED: &str = "publickey";
const COULD_NOT_RESOLVE_HOST: &str = "could not resolve hostname";
const NETWORK_UNREACHABLE: &str = "network is unreachable";
const NO_ROUTE_TO_HOST: &str = "no route to host";
const CONNECTION_REFUSED: &str = "connection refused";
const CONNECTION_TIMED_OUT: &str = "connection timed out";
const HOST_KEY_VERIFICATION_FAILED: &str = "host key verification failed";
const HOST_IDENTIFICATION_CHANGED: &str = "remote host identification has changed";
const REVOKED_HOST_KEY: &str = "revoked host key";
const REVOKED_BY_FILE: &str = "revoked by file";
const REPOSITORY_NOT_FOUND: &str = "repository not found";
const REMOTE_STDERR_PREFIX: &str = "remote:";

pub(crate) type CheckpointHook<'a> = &'a dyn Fn(TransportCheckpointPhase) -> Result<(), Error>;

#[derive(Clone, Copy)]
pub(crate) struct SshContext<'repo, 'a> {
    pub(crate) repo: Option<&'repo Repository>,
    pub(crate) remote_name: Option<&'repo str>,
    pub(crate) environment: GitEnvironmentPolicy,
    pub(crate) cancelled: Option<&'a dyn Fn() -> bool>,
    pub(crate) checkpoint: Option<CheckpointHook<'a>>,
}

impl<'repo, 'a> SshContext<'repo, 'a> {
    pub(crate) fn new(repo: &'repo Repository, environment: GitEnvironmentPolicy) -> Self {
        Self { repo: Some(repo), ..Self::detached(environment) }
    }

    pub(crate) fn detached(environment: GitEnvironmentPolicy) -> Self {
        Self { repo: None, remote_name: None, environment, cancelled: None, checkpoint: None }
    }
}

struct SshCommand {
    line: OsString,
    shell: bool,
}

#[derive(Default)]
struct Supervision {
    pid: Option<i32>,
    foreground: Option<TerminalForeground>,
    stderr: Vec<u8>,
    exit: Option<(i32, i32)>,
    abort: Option<Error>,
}

pub(crate) struct SshSession<'a> {
    command: CString,
    command_is_shell: bool,
    cwd: Option<CString>,
    env: Vec<CString>,
    interactive: bool,
    upload_pack: Option<CString>,
    receive_pack: Option<CString>,
    idle_timeout: Duration,
    cancelled: Option<&'a dyn Fn() -> bool>,
    checkpoint: Option<CheckpointHook<'a>>,
    supervision: RefCell<Supervision>,
}

impl<'a> SshSession<'a> {
    pub(crate) fn open(
        url: &str,
        source: &dyn CredentialSource,
        intent: RemoteIntent,
        context: SshContext<'_, 'a>,
    ) -> Result<Self, Error> {
        let policy = authorize(source, url, intent)?;
        let interactive = source.interactive_credentials();
        let config = match context.repo {
            Some(repo) => repo.config(),
            None if matches!(policy, SshTransport::Agent { .. })
                || std::env::var_os(GIT_SSH_COMMAND).is_some() =>
            {
                Config::new()
            }
            None => Config::open_default(),
        }
        .and_then(|mut config| config.snapshot())
        .map_err(|error| crate::repository::git_err(SSH, error))?;
        let mut command = ssh_command(&policy, &config)?;
        if source.unattended() {
            let remote_name = context.remote_name.ok_or_else(transport_failed)?;
            if let Some(reason) = unattended_fetch_refusal(&config, remote_name, url)? {
                return Err(Error::AutomaticFetchRefused {
                    remote_name: remote_name.to_owned(),
                    reason,
                });
            }
            let (prepared, question) = unattended_ssh(command, &config, url, context)?;
            if let Some(question) = question {
                let allowed = AutomaticFetchChoice::Allowed { digest: question.digest.clone() };
                if source.automatic_fetch_choice(remote_name) != Some(allowed) {
                    return Err(Error::AutomaticFetchAsks {
                        remote_name: remote_name.to_owned(),
                        question,
                    });
                }
            }
            command = prepared;
        }
        if let (SshTransport::UserConfig, Some(repo)) = (&policy, context.repo) {
            prepare(repo, &config, url)?;
        }
        let cwd = context
            .repo
            .map(repository_directory)
            .transpose()?
            .map(|path| c_string(path.as_os_str().as_bytes().to_vec()))
            .transpose()?;
        Ok(Self {
            command: c_string(command.line.into_vec())?,
            command_is_shell: command.shell,
            cwd,
            env: environment(&policy, context.environment, interactive, source.unattended())?,
            interactive,
            upload_pack: server_command(&config, context.remote_name, UPLOAD_PACK_CONFIG_SUFFIX)?,
            receive_pack: server_command(&config, context.remote_name, RECEIVE_PACK_CONFIG_SUFFIX)?,
            idle_timeout: command_timeout()?,
            cancelled: context.cancelled,
            checkpoint: context.checkpoint,
            supervision: RefCell::default(),
        })
    }

    fn offered_keys(&self, url: &str) -> Result<Vec<String>, Error> {
        let directory = match &self.cwd {
            Some(cwd) => PathBuf::from(OsStr::from_bytes(cwd.as_bytes())),
            None => std::env::current_dir().map_err(|_| transport_failed())?,
        };
        let line = OsStr::from_bytes(self.command.as_bytes());
        let mut query = if self.command_is_shell {
            let mut script = line.to_os_string();
            script.push(SHELL_ARGUMENTS);
            let mut query = shared_types::child_environment::command(SHELL);
            query.arg(SHELL_COMMAND_FLAG).arg(script).arg(SSH);
            query
        } else {
            shared_types::child_environment::command(line)
        };
        offered_keys(&ssh_config(&mut query, url)?, url, &directory)
    }

    pub(crate) fn exec(&self) -> SshExec<'_> {
        let mut supervision = self.supervision.borrow_mut();
        supervision.stderr.clear();
        supervision.exit = None;
        SshExec {
            command: self.command.clone(),
            command_is_shell: self.command_is_shell,
            cwd: self.cwd.clone(),
            env: self.env.clone(),
            detach_terminal: !self.interactive,
            upload_pack: self.upload_pack.clone(),
            receive_pack: self.receive_pack.clone(),
            monitor: self,
        }
    }

    pub(crate) fn release(&self) -> Result<(), Error> {
        let mut supervision = self.supervision.borrow_mut();
        supervision.pid = None;
        match supervision.foreground.take() {
            Some(foreground) => foreground.restore(),
            None => Ok(()),
        }
    }

    pub(crate) fn failure(&self, operation: &'static str, url: &str) -> Option<Error> {
        let mut supervision = self.supervision.borrow_mut();
        if let Some(abort) = supervision.abort.take() {
            return Some(abort);
        }
        match supervision.exit.take() {
            Some((0, 0)) | None => None,
            Some((COMMAND_NOT_FOUND_EXIT, 0)) => {
                Some(Error::RemoteTransport { reason: TRANSPORT_PROGRAM_MISSING })
            }
            Some(_) => {
                let failed = classify_failure(operation, &supervision.stderr);
                Some(match classify_network_error(failed, url) {
                    Error::Authentication { host, username } => {
                        let advice = key_advice(&host, self.offered_keys(url));
                        Error::SshKeyRejected { host, username, advice }
                    }
                    other => other,
                })
            }
        }
    }

    fn run(&self, url: &str, remote_command: &str, limit: usize) -> Result<Vec<u8>, Error> {
        let failed = |_| transport_failed();
        let mut errors = tempfile::tempfile().map_err(failed)?;
        let mut command = self.remote_command(url, remote_command)?;
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(errors.try_clone().map_err(failed)?)
            .spawn()
            .map_err(|error| match error.kind() {
                std::io::ErrorKind::NotFound => {
                    Error::RemoteTransport { reason: TRANSPORT_PROGRAM_MISSING }
                }
                _ => transport_failed(),
            })?;
        let output = child.stdout.take().ok_or_else(transport_failed)?;
        let (delivery, delivered) = mpsc::channel();
        thread::spawn(move || delivery.send(read_capped_output(output, limit)));
        let status = self.wait(&mut child)?;
        let mut diagnostics = Vec::new();
        errors.rewind().map_err(failed)?;
        errors.take(STDERR_LIMIT as u64).read_to_end(&mut diagnostics).map_err(failed)?;
        self.error_output(&diagnostics);
        self.record_exit(status);
        let (content, exceeded) = delivered
            .recv_timeout(OUTPUT_DRAIN)
            .map_err(|_| transport_failed())?
            .map_err(|_| transport_failed())?;
        if exceeded { Err(transport_failed()) } else { Ok(content) }
    }

    fn remote_command(&self, url: &str, remote_command: &str) -> Result<Command, Error> {
        let destination = checked_destination(url)?;
        let line = OsStr::from_bytes(self.command.as_bytes());
        let mut command = if self.command_is_shell {
            let mut script = line.to_os_string();
            script.push(SHELL_ARGUMENTS);
            let mut command = shared_types::child_environment::command(SHELL);
            command.arg(SHELL_COMMAND_FLAG).arg(script).arg(SSH);
            command
        } else {
            shared_types::child_environment::command(line)
        };
        if let (_, Some(port)) = ssh_url_options(url) {
            command.arg(PORT_FLAG).arg(port);
        }
        command.arg(destination).arg(remote_command).env_clear();
        for entry in &self.env {
            let entry = entry.as_bytes();
            if let Some(end) = entry.iter().position(|byte| *byte == b'=') {
                command.env(OsStr::from_bytes(&entry[..end]), OsStr::from_bytes(&entry[end + 1..]));
            }
        }
        if let Some(cwd) = &self.cwd {
            command.current_dir(OsStr::from_bytes(cwd.as_bytes()));
        }
        if self.interactive {
            command.process_group(0);
        } else {
            unsafe {
                command.pre_exec(|| {
                    rustix::process::setsid().map(|_| ()).map_err(std::io::Error::from)
                });
            }
        }
        Ok(command)
    }

    fn wait(&self, child: &mut Child) -> Result<ExitStatus, Error> {
        let raw_pid = i32::try_from(child.id()).map_err(|_| transport_failed())?;
        let group = Pid::from_raw(raw_pid).ok_or_else(transport_failed)?;
        let started = Instant::now();
        loop {
            if let Some(status) = child.try_wait().map_err(|_| transport_failed())? {
                return Ok(status);
            }
            if !self.keep_running(raw_pid, started.elapsed()) {
                match kill_process_group(group, Signal::KILL) {
                    Ok(()) | Err(Errno::SRCH) => {}
                    Err(_) => return Err(transport_failed()),
                }
                return child.wait().map_err(|_| transport_failed());
            }
            thread::sleep(POLL_INTERVAL);
        }
    }

    fn record_exit(&self, status: ExitStatus) {
        let exit = match (status.code(), status.signal()) {
            (Some(code), _) => (code, 0),
            (None, Some(signal)) => (0, signal),
            (None, None) => return,
        };
        self.supervision.borrow_mut().exit = Some(exit);
    }

    fn launch_checkpoint(&self) -> Result<(), Error> {
        match self.checkpoint {
            Some(checkpoint) => checkpoint(TransportCheckpointPhase::BeforeDispatch),
            None => Ok(()),
        }
    }

    fn supervise(&self, raw_pid: i32, idle: Duration) -> Result<(), Error> {
        let pid = Pid::from_raw(raw_pid).ok_or_else(transport_failed)?;
        if self.interactive {
            self.control_job(pid, raw_pid)?;
        }
        if self.cancelled.is_some_and(|cancelled| cancelled()) {
            return Err(Error::RemoteTransport { reason: SSH_COMMAND_CANCELLED });
        }
        self.launch_checkpoint()?;
        if !self.interactive {
            if child_stopped(pid)?.is_some() {
                return Err(Error::RemoteTransport { reason: SSH_COMMAND_STOPPED });
            }
            if idle >= self.idle_timeout {
                return Err(Error::RemoteTransport { reason: SSH_COMMAND_TIMEOUT });
            }
        }
        Ok(())
    }

    fn control_job(&self, pid: Pid, raw_pid: i32) -> Result<(), Error> {
        if child_exited(pid)? {
            return Ok(());
        }
        let mut supervision = self.supervision.borrow_mut();
        let launch = || self.launch_checkpoint();
        if supervision.pid != Some(raw_pid) {
            if let Some(previous) = supervision.foreground.take() {
                previous.restore()?;
            }
            supervision.foreground =
                TerminalForeground::new(pid, ChildResume::AfterTerminalAccessStop, Some(&launch))?;
            supervision.pid = Some(raw_pid);
        }
        if let Some(signal) = child_stopped(pid)? {
            if let Some(foreground) = supervision.foreground.as_ref() {
                if resume_terminal_access_stop(pid, signal, || {
                    foreground.set_child_foreground(pid)
                })? {
                    return Ok(());
                }
                return foreground.suspend_child(pid, signal);
            }
            suspend_background_job()?;
            supervision.foreground =
                TerminalForeground::new(pid, ChildResume::ObservedStop(signal), None)?;
            if supervision.foreground.is_none() {
                return Err(Error::RemoteTransport { reason: SSH_COMMAND_STOPPED });
            }
            return Ok(());
        }
        if let Some(foreground) = supervision.foreground.as_ref() {
            resume_late_terminal_stops(pid, || foreground.set_child_foreground(pid))?;
        }
        Ok(())
    }
}

impl SshExecMonitor for SshSession<'_> {
    fn keep_running(&self, pid: i32, idle: Duration) -> bool {
        match self.supervise(pid, idle) {
            Ok(()) => true,
            Err(error) => {
                self.supervision.borrow_mut().abort.get_or_insert(error);
                false
            }
        }
    }

    fn error_output(&self, data: &[u8]) {
        let mut supervision = self.supervision.borrow_mut();
        supervision.stderr.extend_from_slice(data);
        let excess = supervision.stderr.len().saturating_sub(STDERR_LIMIT);
        supervision.stderr.drain(..excess);
    }

    fn exited(&self, exit_code: i32, signal: i32) {
        self.supervision.borrow_mut().exit = Some((exit_code, signal));
    }
}

pub(crate) fn run_over_ssh(
    url: &str,
    source: &dyn CredentialSource,
    context: SshContext<'_, '_>,
    remote_command: &str,
    limit: usize,
) -> Result<Vec<u8>, Error> {
    let session = SshSession::open(url, source, RemoteIntent::Fetch, context)?;
    let answered = session.run(url, remote_command, limit);
    session.release()?;
    match session.failure(SSH, url) {
        Some(failure) => Err(failure),
        None => answered,
    }
}

pub(super) fn checked_destination(url: &str) -> Result<String, Error> {
    let destination = destination(url);
    if destination.starts_with(OPTION_PREFIX) { Err(transport_failed()) } else { Ok(destination) }
}

fn destination(url: &str) -> String {
    let (login, is_address) = match url.split_once(SCHEME_SEPARATOR) {
        Some((_, remainder)) => (up_to(remainder, PATH_SEPARATOR), true),
        None => (url, false),
    };
    let (user, host) = match login.split_once(USERINFO_SEPARATOR) {
        Some((user, host)) if is_address || !user.contains(PORT_SEPARATOR) => (Some(user), host),
        _ => (None, login),
    };
    let host = if is_address || host.starts_with(IPV6_LITERAL_OPEN) {
        host_and_port(host).0
    } else {
        up_to(host, PORT_SEPARATOR)
    };
    match user {
        Some(user) => format!("{user}{USERINFO_SEPARATOR}{host}"),
        None => host.to_owned(),
    }
}

fn authorize(
    source: &dyn CredentialSource,
    url: &str,
    intent: RemoteIntent,
) -> Result<SshTransport, Error> {
    let request = CredentialRequest::new(
        RemoteIdentity::of_ssh_remote(url)?,
        url.to_owned(),
        ssh_url_options(url).0.map(str::to_owned),
        AllowedCredentialKinds {
            default_helper: false,
            username: true,
            ssh_agent: true,
            user_pass_plaintext: false,
        },
        intent,
    );
    source.ssh_transport(&request)
}

fn ssh_command(policy: &SshTransport, config: &Config) -> Result<SshCommand, Error> {
    if let SshTransport::Agent { .. } = policy {
        return Ok(SshCommand { line: SSH_BATCH_COMMAND.into(), shell: true });
    }
    if let Some(line) = std::env::var_os(GIT_SSH_COMMAND) {
        return Ok(SshCommand { line, shell: true });
    }
    if let Some(line) = optional_config(config.get_string(CORE_SSH_COMMAND), SSH)? {
        return Ok(SshCommand { line: line.into(), shell: true });
    }
    if let Some(line) = std::env::var_os(GIT_SSH) {
        return Ok(SshCommand { line, shell: false });
    }
    Ok(SshCommand { line: SSH.into(), shell: false })
}

pub(crate) fn unattended_question(
    url: &str,
    config: &Config,
    context: SshContext<'_, '_>,
) -> Result<Option<Box<AutomaticFetchQuestion>>, Error> {
    let command = ssh_command(&SshTransport::UserConfig, config)?;
    Ok(unattended_ssh(command, config, url, context)?.1)
}

fn unattended_ssh(
    command: SshCommand,
    config: &Config,
    url: &str,
    context: SshContext<'_, '_>,
) -> Result<(SshCommand, Option<Box<AutomaticFetchQuestion>>), Error> {
    let directory = match context.repo {
        Some(repo) => repository_directory(repo)?.to_path_buf(),
        None => std::env::current_dir().map_err(|_| transport_failed())?,
    };
    let remote_name = context.remote_name.ok_or_else(transport_failed)?;
    let mut line = if command.shell {
        command.line
    } else {
        let mut quoted = OsString::from("'");
        for (index, part) in command.line.as_bytes().split(|byte| *byte == b'\'').enumerate() {
            if index > 0 {
                quoted.push("'\\''");
            }
            quoted.push(std::ffi::OsStr::from_bytes(part));
        }
        quoted.push("'");
        quoted
    };
    let refused = || Error::AutomaticFetchRefused {
        remote_name: remote_name.to_owned(),
        reason: AutomaticFetchRefusal::SshMayAsk,
    };
    let environment = context.environment;
    let (options, agent) = unattended_ssh_config(&line, url, &directory, environment)?
        .unattended_options(url, &directory)?
        .ok_or_else(refused)?;
    line.push(UNATTENDED_SSH_OPTIONS);
    line.push(options);
    let effective = unattended_ssh_config(&line, url, &directory, environment)?;
    if effective.may_ask()? {
        return Err(refused());
    }
    let key = format!("{REMOTE_CONFIG_PREFIX}{remote_name}{UPLOAD_PACK_CONFIG_SUFFIX}");
    let own_command = repository_value(config, &key)?;
    let route = effective.route();
    let question = (own_command.is_some() || route.is_some() || agent.is_some()).then(|| {
        let parts = [Some(url), own_command.as_deref(), route.as_deref(), agent.as_deref()];
        Box::new(AutomaticFetchQuestion {
            address: shown_address(url),
            digest: question_digest(parts),
            command: own_command,
            route,
            agent,
        })
    });
    Ok((SshCommand { line, shell: true }, question))
}

fn shown_address(url: &str) -> String {
    let Some((scheme, remainder)) = url.split_once(SCHEME_SEPARATOR) else {
        return url.to_owned();
    };
    let (authority, path) = match remainder.find(PATH_SEPARATOR) {
        Some(index) => remainder.split_at(index),
        None => (remainder, ""),
    };
    match authority.rsplit_once(USERINFO_SEPARATOR) {
        Some((userinfo, host)) => format!(
            "{scheme}{SCHEME_SEPARATOR}{}{USERINFO_SEPARATOR}{host}{path}",
            up_to(userinfo, PORT_SEPARATOR)
        ),
        None => url.to_owned(),
    }
}

fn repository_value(config: &Config, key: &str) -> Result<Option<String>, Error> {
    let entry = match config.get_entry(key) {
        Ok(entry) => entry,
        Err(error) if error.code() == git2::ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(crate::repository::git_err(SSH, error)),
    };
    if !matches!(entry.level(), git2::ConfigLevel::Local | git2::ConfigLevel::Worktree) {
        return Ok(None);
    }
    let value = entry.value().map_err(|error| crate::repository::git_err(SSH, error))?;
    Ok(Some(value.to_owned()))
}

fn question_digest(parts: [Option<&str>; 4]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        match part {
            Some(text) => {
                hasher.update(text.len().to_le_bytes());
                hasher.update(text.as_bytes());
            }
            None => hasher.update(usize::MAX.to_le_bytes()),
        }
    }
    hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

fn unattended_ssh_config(
    line: &std::ffi::OsStr,
    url: &str,
    directory: &std::path::Path,
    environment: GitEnvironmentPolicy,
) -> Result<SshConfig, Error> {
    let mut query = shared_types::child_environment::command(SHELL);
    let mut query_line = line.to_os_string();
    query_line.push(SHELL_ARGUMENTS);
    query.arg(SHELL_COMMAND_FLAG).arg(query_line).arg(SSH);
    for key in REPOSITORY_ENVIRONMENT.into_iter().chain(inherited_config_variables(environment)) {
        query.env_remove(key);
    }
    query.current_dir(directory).envs(UNATTENDED_ENVIRONMENT);
    ssh_config(&mut query, url)
}

fn server_command(
    config: &Config,
    remote_name: Option<&str>,
    suffix: &str,
) -> Result<Option<CString>, Error> {
    let Some(remote_name) = remote_name else {
        return Ok(None);
    };
    let key = format!("{REMOTE_CONFIG_PREFIX}{remote_name}{suffix}");
    optional_config(config.get_string(&key), SSH)?
        .map(|command| c_string(command.into_bytes()))
        .transpose()
}

fn environment(
    policy: &SshTransport,
    environment: GitEnvironmentPolicy,
    interactive: bool,
    unattended: bool,
) -> Result<Vec<CString>, Error> {
    let mut removed: Vec<&str> = REPOSITORY_ENVIRONMENT.to_vec();
    removed.extend(inherited_config_variables(environment));
    let mut added: Vec<(&str, OsString)> = Vec::new();
    if !interactive {
        added.push((GIT_TERMINAL_PROMPT, PROMPT_DISABLED.into()));
    }
    if unattended {
        added.extend(UNATTENDED_ENVIRONMENT.map(|(key, value)| (key, value.into())));
    }
    if let SshTransport::Agent { socket } = policy {
        removed.push(GIT_SSH);
        added.push((SSH_AGENT_VARIABLE, socket.into()));
    }
    removed.extend(added.iter().map(|(name, _)| *name));
    shared_types::child_environment::inherited()
        .into_iter()
        .filter(|(name, _)| !removed.iter().any(|removed| name == removed))
        .chain(added.into_iter().map(|(name, value)| (OsString::from(name), value)))
        .map(|(mut entry, value)| {
            entry.push("=");
            entry.push(value);
            c_string(entry.into_vec())
        })
        .collect()
}

fn c_string(bytes: Vec<u8>) -> Result<CString, Error> {
    CString::new(bytes).map_err(|_| Error::Validation { reason: SSH_SETTING_INVALID.to_owned() })
}

pub(super) fn transport_failed() -> Error {
    Error::RemoteTransport { reason: SSH_TRANSPORT_FAILED }
}

pub(super) fn classify_failure(operation: &'static str, stderr: &[u8]) -> Error {
    let lower = String::from_utf8_lossy(stderr).to_ascii_lowercase();
    let local = lower
        .lines()
        .filter(|line| !line.trim_start().starts_with(REMOTE_STDERR_PREFIX))
        .collect::<Vec<_>>()
        .join("\n");
    let markers = [
        HOST_IDENTIFICATION_CHANGED,
        REVOKED_HOST_KEY,
        REVOKED_BY_FILE,
        AUTHENTICATION_DENIED,
        PUBLIC_KEY_DENIED,
        COULD_NOT_RESOLVE_HOST,
        NETWORK_UNREACHABLE,
        NO_ROUTE_TO_HOST,
        CONNECTION_REFUSED,
        CONNECTION_TIMED_OUT,
        HOST_KEY_VERIFICATION_FAILED,
        REPOSITORY_NOT_FOUND,
        NO_SUCH_REMOTE,
    ];
    let Some(detail) = markers.iter().find(|marker| local.contains(**marker)).copied() else {
        let tail = shared_errors::StderrTail::from_stderr(stderr);
        return if tail.as_str().is_empty() {
            transport_failed()
        } else {
            Error::Git { operation, detail: tail.to_string() }
        };
    };
    Error::Git { operation, detail: detail.to_owned() }
}

fn host_key_failure(error: &Error, url: &str) -> Option<Error> {
    let Error::Git { detail, .. } = error else {
        return None;
    };
    let distrusted = match detail.as_str() {
        HOST_IDENTIFICATION_CHANGED | REVOKED_HOST_KEY | REVOKED_BY_FILE => true,
        HOST_KEY_VERIFICATION_FAILED => false,
        _ => return None,
    };
    let identity = match RemoteIdentity::parse(url) {
        Ok(identity) => identity,
        Err(validation) => return Some(validation),
    };
    let host = typed_host(url, identity.host())?;
    let user = ssh_url_options(url)
        .0
        .filter(|user| is_plain_user(user))
        .map(|user| format!("{user}@"))
        .into_iter()
        .collect::<String>();
    let port: String =
        ssh_url_options(url).1.into_iter().map(|port| format!(" -p {port}")).collect();
    let detail = if distrusted {
        format!(
            "WARNING: the SSH key of '{host}' is revoked or is not the one this computer \
             remembers. Someone may be intercepting the connection. Do not connect until the \
             server's administrator has confirmed the new key."
        )
    } else {
        format!(
            "This computer does not know the SSH key of '{host}' yet. Connect once in a terminal \
             with 'ssh -T{port} {user}{host}', compare the fingerprint it shows with the one the host \
             publishes, accept it, then try again."
        )
    };
    Some(Error::Git { operation: SSH_HOST_KEY_OPERATION, detail })
}

fn key_advice(host: &str, keys: Result<Vec<String>, Error>) -> String {
    let agent = if agent_available() { " and any key in the SSH agent" } else { "" };
    let tried = match keys {
        Ok(names) if !names.is_empty() => {
            format!("Keys offered: {}{agent}.", names.join(", "))
        }
        Ok(_) if agent.is_empty() => "No SSH key was found on this computer.".to_owned(),
        Ok(_) => "No key file was found; only keys in the SSH agent were offered.".to_owned(),
        Err(_) => "Which keys were offered could not be read.".to_owned(),
    };
    format!(
        "'{host}' did not accept an SSH key. {tried} Create one with 'ssh-keygen -t ed25519' or \
         add yours to the SSH agent, register it with your account on the host, then try again, \
         or use an HTTPS address instead."
    )
}

fn typed_host<'a>(url: &'a str, host: &str) -> Option<&'a str> {
    let scheme = url.find(SCHEME_SEPARATOR).map_or(0, |at| at + SCHEME_SEPARATOR.len());
    let start = scheme + ssh_url_options(url).0.map_or(0, |user| user.len() + 1);
    let start = start + url.get(start..)?.to_ascii_lowercase().find(host)?;
    url.get(start..start + host.len())
}

fn is_plain_user(user: &str) -> bool {
    !user.starts_with('-')
        && user.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
}

fn classify_network_error(error: Error, url: &str) -> Error {
    if let Some(failure) = host_key_failure(&error, url) {
        return failure;
    }
    let cause = match &error {
        Error::Git { detail, .. } => match detail.as_str() {
            AUTHENTICATION_DENIED | PUBLIC_KEY_DENIED => None,
            COULD_NOT_RESOLVE_HOST => Some(TransportCause::Dns),
            NETWORK_UNREACHABLE | NO_ROUTE_TO_HOST => Some(TransportCause::Unreachable),
            CONNECTION_REFUSED => Some(TransportCause::ConnectionRefused),
            CONNECTION_TIMED_OUT => Some(TransportCause::TimedOut),
            REPOSITORY_NOT_FOUND => Some(TransportCause::RepositoryNotFound),
            _ => return error,
        },
        Error::RemoteTransport { reason } if *reason == SSH_TRANSPORT_FAILED => {
            Some(TransportCause::Protocol)
        }
        _ => return error,
    };
    let identity = match RemoteIdentity::of_ssh_remote(url) {
        Ok(identity) => identity,
        Err(validation) => return validation,
    };
    let host = identity.host().to_owned();
    let username = ssh_url_options(url).0.map(str::to_owned);
    match cause {
        Some(cause) => Error::Transport { host, username, cause },
        None => Error::Authentication { host, username },
    }
}

#[cfg(test)]
#[path = "../tests/unit/ssh_session.rs"]
mod tests;
