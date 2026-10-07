use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStderr, Command, Stdio};
use std::time::{Duration, Instant};

use git2::{ConfigLevel, Repository, RepositoryInitOptions};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
use shared_errors::Error;

use crate::repository::git_err;

const GIT: &str = "git";
const FETCH_REF: &str = "refs/gitvane/fetched";
const POLL_INTERVAL: Duration = Duration::from_millis(10);
const STDERR_LIMIT: usize = 8192;
const READ_CHUNK: usize = 4096;
const READS_PER_POLL: usize = 8;
// see NGG-455: a concurrent fork holding a write fd makes execve fail ETXTBSY.
const SPAWN_ATTEMPTS: usize = 4;
const TIMEOUT: &str = "subtree fetch exceeded its time budget";
const TRANSPORT_CONFIG: &str = "gitvane-transport.config";
const PRIVATE_CONFIG_MODE: u32 = 0o600;
const HTTP_CONFIG_PREFIX: &str = "http.";
const EXTRA_HEADER_KEY: &str = "extraheader";
const CONFIGURATION: [&str; 10] = [
    "credential.helper=",
    "credential.interactive=false",
    "core.hooksPath=/dev/null",
    "http.followRedirects=false",
    "http.sslVerify=true",
    "protocol.allow=never",
    "protocol.http.allow=always",
    "protocol.https.allow=always",
    "protocol.git.allow=always",
    "fetch.writeCommitGraph=false",
];

enum TransportKey {
    Proxy,
    SslCaInfo,
    SslCaPath,
    ExtraHeader,
}

impl TransportKey {
    fn allowed(name: &str) -> bool {
        let normalized = name.to_ascii_lowercase();
        let scoped =
            normalized.starts_with("http.http://") || normalized.starts_with("http.https://");
        [Self::Proxy, Self::SslCaInfo, Self::SslCaPath, Self::ExtraHeader].iter().any(|key| {
            let suffix = match key {
                Self::Proxy => "proxy",
                Self::SslCaInfo => "sslcainfo",
                Self::SslCaPath => "sslcapath",
                Self::ExtraHeader => "extraheader",
            };
            normalized == format!("http.{suffix}")
                || scoped && normalized.ends_with(&format!(".{suffix}"))
        })
    }
}

struct TransportSetting {
    name: String,
    value: String,
    level: ConfigLevel,
}

fn transport_settings(
    operation: &'static str,
    repository: &Repository,
    destination: &str,
    configured: bool,
) -> Result<Vec<String>, Error> {
    let config = repository.config().map_err(|error| git_err(operation, error))?;
    let mut entries = config.entries(None).map_err(|error| git_err(operation, error))?;
    let mut settings = Vec::new();
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(|error| git_err(operation, error))?;
        let name = entry.name().map_err(|error| git_err(operation, error))?;
        if !TransportKey::allowed(name) {
            continue;
        }
        if !header_matches_destination(name, destination, configured) {
            continue;
        }
        if !entry.has_value() {
            return Err(fault(operation, format!("transport setting {name} has no value")));
        }
        let value = entry.value().map_err(|error| git_err(operation, error))?;
        settings.push(TransportSetting {
            name: name.to_string(),
            value: value.to_string(),
            level: entry.level(),
        });
    }
    settings.sort_by_key(|setting| setting.level as i32);
    Ok(settings.into_iter().map(|setting| format!("{}={}", setting.name, setting.value)).collect())
}

fn header_matches_destination(name: &str, destination: &str, configured: bool) -> bool {
    let normalized = name.to_ascii_lowercase();
    if normalized == format!("{HTTP_CONFIG_PREFIX}{EXTRA_HEADER_KEY}") {
        return configured;
    }
    let suffix = format!(".{EXTRA_HEADER_KEY}");
    if !normalized.ends_with(&suffix) {
        return true;
    }
    let Some(scope) = name.get(HTTP_CONFIG_PREFIX.len()..name.len() - suffix.len()) else {
        return false;
    };
    let (Ok(scope), Ok(destination)) = (url::Url::parse(scope), url::Url::parse(destination))
    else {
        return false;
    };
    if scope.scheme() != destination.scheme()
        || scope.host_str() != destination.host_str()
        || scope.port_or_known_default() != destination.port_or_known_default()
        || scope.username() != destination.username()
        || scope.password() != destination.password()
        || scope.query().is_some()
        || scope.fragment().is_some()
    {
        return false;
    }
    let Some(remainder) = destination.path().strip_prefix(scope.path()) else {
        return false;
    };
    remainder.is_empty() || scope.path().ends_with('/') || remainder.starts_with('/')
}

pub(super) fn fetch(
    operation: &'static str,
    prefix: &str,
    repository: &Repository,
    url: &str,
    git_ref: &str,
    budget: Duration,
    configured: bool,
) -> Result<tempfile::TempDir, Error> {
    let transport = transport_settings(operation, repository, url, configured)?;
    let directory = tempfile::tempdir().map_err(|error| fault(operation, error))?;
    let outcome = Repository::init_opts(
        directory.path(),
        RepositoryInitOptions::new().bare(true).external_template(false),
    )
    .map_err(|error| git_err(operation, error))
    .and_then(|_| {
        run(
            operation,
            prefix,
            Path::new(GIT),
            directory.path(),
            FetchOptions { url, git_ref, budget, transport: &transport },
        )
    });
    if let Err(error) = outcome {
        return match directory.close() {
            Ok(()) => Err(error),
            Err(cleanup) => Err(Error::SubtreeRollbackFailed {
                operation,
                prefix: prefix.to_string(),
                original: Box::new(error),
                rollback_detail: cleanup.to_string(),
            }),
        };
    }
    Ok(directory)
}

pub(super) fn fetched_ref() -> &'static str {
    FETCH_REF
}

fn fault(operation: &'static str, detail: impl std::fmt::Display) -> Error {
    Error::Git { operation, detail: detail.to_string() }
}

fn config_value(operation: &'static str, value: &str) -> Result<String, Error> {
    if value.chars().any(char::is_control) {
        return Err(fault(operation, "transport setting contains a control character"));
    }
    Ok(value.replace('\\', "\\\\").replace('"', "\\\""))
}

fn write_transport_config(
    operation: &'static str,
    directory: &Path,
    transport: &[String],
) -> Result<std::path::PathBuf, Error> {
    let path = directory.join(TRANSPORT_CONFIG);
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(PRIVATE_CONFIG_MODE)
        .open(&path)
        .map_err(|error| fault(operation, error))?;
    for setting in transport {
        let (name, value) = setting
            .split_once('=')
            .ok_or_else(|| fault(operation, "transport setting has no value"))?;
        if !TransportKey::allowed(name) {
            return Err(fault(operation, "transport setting is not allowed"));
        }
        let (section, key) = match name.strip_prefix("http.") {
            Some(key) if !key.contains('.') => ("[http]".to_string(), key),
            Some(scoped) => {
                let (url, key) = scoped
                    .rsplit_once('.')
                    .ok_or_else(|| fault(operation, "transport setting has no key"))?;
                (format!("[http \"{}\"]", config_value(operation, url)?), key)
            }
            None => return Err(fault(operation, "transport setting has no HTTP section")),
        };
        writeln!(file, "{section}\n\t{key} = \"{}\"", config_value(operation, value)?)
            .map_err(|error| fault(operation, error))?;
    }
    file.flush().map_err(|error| fault(operation, error))?;
    Ok(path)
}

struct FetchOptions<'a> {
    url: &'a str,
    git_ref: &'a str,
    budget: Duration,
    transport: &'a [String],
}

fn run(
    operation: &'static str,
    prefix: &str,
    program: &Path,
    directory: &Path,
    options: FetchOptions<'_>,
) -> Result<(), Error> {
    let FetchOptions { url, git_ref, budget, transport } = options;
    let executable_path = std::env::var_os("PATH")
        .ok_or_else(|| fault(operation, "PATH is unavailable for subtree fetch"))?;
    let transport_config = write_transport_config(operation, directory, transport)?;
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("PATH", executable_path)
        .env("HOME", directory)
        .env("XDG_CONFIG_HOME", directory)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_CONFIG_GLOBAL", transport_config)
        .env("GIT_CONFIG_COUNT", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "/usr/bin/false")
        .env("SSH_ASKPASS", "/usr/bin/false")
        .env("LC_ALL", "C");
    command.arg("--git-dir").arg(directory);
    for setting in CONFIGURATION {
        command.arg("-c").arg(setting);
    }
    command
        .arg("fetch")
        .arg("--no-tags")
        .arg("--no-recurse-submodules")
        .arg("--no-write-fetch-head")
        .arg("--no-auto-maintenance")
        .arg("--")
        .arg(url)
        .arg(format!("+{git_ref}:{FETCH_REF}"));
    command
        .current_dir(directory)
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let deadline = Instant::now() + budget;
    let mut child = spawn(operation, &mut command)?;
    let result = drive(operation, &mut child, deadline);
    let cleanup = terminate(operation, &mut child);
    match (result, cleanup) {
        (Ok(()), Ok(())) => Ok(()),
        (Err(error), Ok(())) => Err(error),
        (Ok(()), Err(error)) => Err(error),
        (Err(error), Err(cleanup)) => Err(Error::SubtreeRollbackFailed {
            operation,
            prefix: prefix.to_string(),
            original: Box::new(error),
            rollback_detail: cleanup.to_string(),
        }),
    }
}

fn spawn(operation: &'static str, command: &mut Command) -> Result<Child, Error> {
    for _ in 1..SPAWN_ATTEMPTS {
        match command.spawn() {
            Ok(child) => return Ok(child),
            Err(error) if Errno::from_io_error(&error) == Some(Errno::TXTBSY) => {
                std::thread::sleep(POLL_INTERVAL);
            }
            Err(error) => return Err(fault(operation, error)),
        }
    }
    command.spawn().map_err(|error| fault(operation, error))
}

fn drive(operation: &'static str, child: &mut Child, deadline: Instant) -> Result<(), Error> {
    let mut stderr = child
        .stderr
        .take()
        .ok_or_else(|| fault(operation, "subtree fetch stderr is unavailable"))?;
    let flags = fcntl_getfl(&stderr).map_err(|error| fault(operation, error))?;
    fcntl_setfl(&stderr, flags | OFlags::NONBLOCK).map_err(|error| fault(operation, error))?;
    let pid = child_pid(operation, child)?;
    let mut excerpt = Vec::new();
    loop {
        if Instant::now() >= deadline {
            return Err(Error::Validation { reason: TIMEOUT.to_string() });
        }
        drain(operation, &mut stderr, &mut excerpt)?;
        if let Some(status) = waitid(
            WaitId::Pid(pid),
            WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
        )
        .map_err(|error| fault(operation, error))?
        {
            drain(operation, &mut stderr, &mut excerpt)?;
            if status.exit_status() == Some(0) {
                return Ok(());
            }
            return Err(fault(
                operation,
                format!(
                    "subtree fetch failed (exit {:?}, signal {:?}): {}",
                    status.exit_status(),
                    status.terminating_signal(),
                    String::from_utf8_lossy(&excerpt)
                ),
            ));
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

fn drain(
    operation: &'static str,
    stderr: &mut ChildStderr,
    excerpt: &mut Vec<u8>,
) -> Result<(), Error> {
    let mut buffer = [0; READ_CHUNK];
    for _ in 0..READS_PER_POLL {
        match stderr.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(count) => {
                let retained = count.min(STDERR_LIMIT.saturating_sub(excerpt.len()));
                excerpt.extend_from_slice(&buffer[..retained]);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(fault(operation, error)),
        }
    }
    Ok(())
}

fn child_pid(operation: &'static str, child: &Child) -> Result<Pid, Error> {
    i32::try_from(child.id())
        .ok()
        .and_then(Pid::from_raw)
        .ok_or_else(|| fault(operation, "subtree fetch process ID is invalid"))
}

fn terminate(operation: &'static str, child: &mut Child) -> Result<(), Error> {
    let pid = child_pid(operation, child)?;
    let signal = match kill_process_group(pid, Signal::KILL) {
        Ok(()) | Err(Errno::SRCH) => Ok(()),
        Err(error) => Err(fault(operation, error)),
    };
    if signal.is_err() {
        child.kill().map_err(|error| fault(operation, error))?;
    }
    child.wait().map_err(|error| fault(operation, error))?;
    signal
}

#[cfg(test)]
#[path = "../../tests/unit/subtree_fetch_process.rs"]
mod tests;
