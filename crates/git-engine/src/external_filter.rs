use std::collections::BTreeMap;
use std::io::{self, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread::{self, JoinHandle};

use encoding_rs::{Encoding, UTF_8};
use git2::{Config, Repository};
use rustix::io::{Errno, retry_on_intr};
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
use shared_errors::Error;

use crate::capped_output::read_capped_output;
use crate::git_environment::{GitEnvironmentPolicy, select_repository_location};
use crate::repository::git_err;
use crate::status::STATUS_RUN_DEADLINE;

const OPERATION: &str = "clean_filter";
const SHELL: &str = "sh";
const SHELL_COMMAND: &str = "-c";
const FILTER_SECTION: &str = "filter";
const CLEAN: &str = "clean";
const PROCESS: &str = "process";
const REQUIRED: &str = "required";
const MAX_CLEANED_BYTES: usize = 1024 * 1024 * 1024;
const MAX_DIAGNOSTIC_BYTES: usize = 4096;
const MARKED_ENCODINGS: [&str; 2] = ["UTF-16", "UTF-16LE-BOM"];
const MAX_PACKET_BYTES: usize = 65_516;
const PACKET_HEADER_BYTES: usize = 4;
const PACKET_RADIX: u32 = 16;
const FLUSH_PACKET: &[u8] = b"0000";
const CLIENT_GREETING: [&str; 2] = ["git-filter-client", "version=2"];
const SERVER_GREETING: [&str; 2] = ["git-filter-server", "version=2"];
const CLEAN_CAPABILITY: &str = "capability=clean";
const CLEAN_COMMAND: &str = "command=clean";
const STATUS_PREFIX: &str = "status=";
const STATUS_SUCCESS: &str = "success";
const STATUS_ERROR: &str = "error";
const STATUS_ABORT: &str = "abort";
const NOT_CONFIGURED: &str = "no clean command is configured";
const NO_WORKTREE: &str = "the repository has no worktree";
const NO_PIPES: &str = "the filter has no pipes";
const NOT_CAPABLE: &str = "the filter process does not clean";
const PATH_NOT_UTF8: &str = "the path is not UTF-8";
const PROTOCOL: &str = "the filter process broke the protocol";
const TOO_LARGE: &str = "the filter output exceeds its bound";
const TIMED_OUT: &str = "the filter did not finish in time";
const HELPER_FAILED: &str = "a filter helper thread failed";

enum Failure {
    TimedOut,
    Filter(String),
}

impl<T: std::fmt::Display> From<T> for Failure {
    fn from(reason: T) -> Self {
        Self::Filter(reason.to_string())
    }
}

impl Failure {
    fn reason(&self) -> &str {
        match self {
            Self::TimedOut => TIMED_OUT,
            Self::Filter(reason) => reason,
        }
    }
}

type Diagnostics = JoinHandle<io::Result<(Vec<u8>, bool)>>;

pub(crate) fn with_clean_filters<T>(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    run: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    with_filter_policy(repo, environment, false, run)
}

pub(crate) fn with_required_clean_filters<T>(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    run: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    with_filter_policy(repo, environment, true, run)
}

fn with_filter_policy<T>(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    require_success: bool,
    run: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    let config = crate::git_environment::readable_repo_config(repo, OPERATION)?;
    let mut filters =
        CleanFilters { repo, environment, config, processes: BTreeMap::new(), require_success };
    let outcome = git2::with_clean_filter(
        &mut |driver: Option<&str>, encoding: Option<&str>, path: &Path, input: &[u8]| {
            filters.clean(driver, encoding, path, input)
        },
        run,
    )
    .map_err(|error| git_err(OPERATION, error))?;
    let finished: Vec<_> = filters
        .processes
        .into_iter()
        .map(|(driver, filter)| {
            filter.finish().map_err(|failure| Error::Git {
                operation: OPERATION,
                detail: format!("clean filter '{driver}' failed: {}", failure.reason()),
            })
        })
        .collect();
    for exit in finished {
        exit?;
    }
    outcome
}

struct CleanFilters<'repo> {
    repo: &'repo Repository,
    environment: GitEnvironmentPolicy,
    config: Config,
    processes: BTreeMap<String, Filter>,
    require_success: bool,
}

impl CleanFilters<'_> {
    fn clean(
        &mut self,
        driver: Option<&str>,
        encoding: Option<&str>,
        path: &Path,
        input: &[u8],
    ) -> Result<Option<Vec<u8>>, git2::Error> {
        let filtered = match driver {
            Some(driver) => self.clean_with(driver, path, input)?,
            None => None,
        };
        let decoded = |content: &[u8]| encoding.and_then(|encoding| decode(encoding, content));
        match filtered {
            Some(content) => Ok(decoded(&content).or(Some(content))),
            None => Ok(decoded(input)),
        }
    }

    fn clean_with(
        &mut self,
        driver: &str,
        path: &Path,
        input: &[u8],
    ) -> Result<Option<Vec<u8>>, git2::Error> {
        let key = |name: &str| format!("{FILTER_SECTION}.{driver}.{name}");
        let required = optional(self.config.get_bool(&key(REQUIRED)))? == Some(true);
        let process = optional(self.config.get_string(&key(PROCESS)))?;
        let command = optional(self.config.get_string(&key(CLEAN)))?;
        let cleaned = match (process, command) {
            (Some(process), _) if !process.is_empty() => {
                self.clean_in_process(driver, process, path, input)
            }
            (None, Some(command)) if !command.is_empty() => self.clean_once(&command, path, input),
            _ => Err(NOT_CONFIGURED.into()),
        };
        match cleaned {
            Ok(content) => Ok(Some(content)),
            Err(Failure::Filter(_)) if !required && !self.require_success => Ok(None),
            Err(failure) => Err(git2::Error::from_str(&format!(
                "clean filter '{driver}' failed: {}",
                failure.reason()
            ))),
        }
    }

    fn start(&self, script: &str) -> Result<Filter, Failure> {
        let mut command = Command::new(SHELL);
        select_repository_location(&mut command, self.repo, self.environment)?;
        let mut child = command
            .arg(SHELL_COMMAND)
            .arg(script)
            .current_dir(self.repo.workdir().ok_or(NO_WORKTREE)?)
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let (Some(input), Some(output), Some(errors)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(NO_PIPES.into());
        };
        Ok(Filter {
            child,
            input,
            output: BufReader::new(output),
            errors: thread::spawn(move || read_capped_output(errors, MAX_DIAGNOSTIC_BYTES)),
            cleans: None,
        })
    }

    fn clean_once(&self, command: &str, path: &Path, input: &[u8]) -> Result<Vec<u8>, Failure> {
        let Filter { mut child, input: mut stdin, output, errors, .. } =
            self.start(&expand(command, utf8(path)?))?;
        let group = Pid::from_child(&child);
        let outcome = within_limit(group, || {
            let (written, output) = thread::scope(|scope| {
                let writer = scope.spawn(move || stdin.write_all(input));
                let output = read_capped_output(output, MAX_CLEANED_BYTES);
                (writer.join(), output)
            });
            (written, output, settle(group, errors))
        });
        let status = child.wait()?;
        let (written, output, diagnostics) = outcome?;
        let (content, exceeded) = output?;
        let diagnostics = diagnostics?;
        match written.map_err(|_| HELPER_FAILED)? {
            Err(error) if error.kind() != io::ErrorKind::BrokenPipe => Err(error.into()),
            _ if exceeded => Err(TOO_LARGE.into()),
            _ if status.success() => Ok(content),
            _ => Err(format!("{status}: {diagnostics}").into()),
        }
    }

    fn clean_in_process(
        &mut self,
        driver: &str,
        command: String,
        path: &Path,
        input: &[u8],
    ) -> Result<Vec<u8>, Failure> {
        let path = utf8(path)?;
        let mut process = match self.processes.remove(driver) {
            Some(process) => process,
            None => self.start(&command)?,
        };
        let group = Pid::from_child(&process.child);
        match within_limit(group, || process.clean(path, input)) {
            Ok(Ok(answer)) => {
                self.processes.insert(driver.to_owned(), process);
                answer.map_err(Failure::from)
            }
            Ok(Err(error)) => {
                kill_group(group)?;
                Err(format!("{error}: {}", process.finish()?).into())
            }
            Err(failure) => {
                process.finish()?;
                Err(failure)
            }
        }
    }
}

struct Filter {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    errors: Diagnostics,
    cleans: Option<bool>,
}

impl Filter {
    fn clean(&mut self, path: &str, input: &[u8]) -> io::Result<Result<Vec<u8>, &'static str>> {
        let cleans = match self.cleans {
            Some(cleans) => cleans,
            None => self.greet()?,
        };
        self.cleans = Some(cleans);
        if !cleans {
            return Ok(Err(NOT_CAPABLE));
        }
        self.write_list(&[CLEAN_COMMAND, &format!("pathname={path}")])?;
        for chunk in input.chunks(MAX_PACKET_BYTES) {
            self.write_packet(chunk)?;
        }
        self.input.write_all(FLUSH_PACKET)?;
        let mut content = Vec::new();
        let mut status = String::new();
        self.read_status(&mut status)?;
        if status == STATUS_SUCCESS {
            while let Some(packet) = self.read_packet()? {
                content.extend(packet);
                if content.len() > MAX_CLEANED_BYTES {
                    return Err(io::Error::other(TOO_LARGE));
                }
            }
            self.read_status(&mut status)?;
        }
        match status.as_str() {
            STATUS_SUCCESS => Ok(Ok(content)),
            STATUS_ERROR => Ok(Err(STATUS_ERROR)),
            STATUS_ABORT => {
                self.cleans = Some(false);
                Ok(Err(STATUS_ABORT))
            }
            _ => Err(io::Error::other(PROTOCOL)),
        }
    }

    fn greet(&mut self) -> io::Result<bool> {
        self.write_list(&CLIENT_GREETING)?;
        if self.read_list()? != SERVER_GREETING {
            return Err(io::Error::other(PROTOCOL));
        }
        self.write_list(&[CLEAN_CAPABILITY])?;
        Ok(self.read_list()?.iter().any(|capability| capability == CLEAN_CAPABILITY))
    }

    fn write_packet(&mut self, data: &[u8]) -> io::Result<()> {
        let mut packet = format!("{:04x}", data.len() + PACKET_HEADER_BYTES).into_bytes();
        packet.extend_from_slice(data);
        self.input.write_all(&packet)
    }

    fn write_list(&mut self, lines: &[&str]) -> io::Result<()> {
        for line in lines {
            self.write_packet(format!("{line}\n").as_bytes())?;
        }
        self.input.write_all(FLUSH_PACKET)
    }

    fn read_packet(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut header = [0; PACKET_HEADER_BYTES];
        self.output.read_exact(&mut header)?;
        let length = std::str::from_utf8(&header)
            .map_err(io::Error::other)
            .and_then(|text| usize::from_str_radix(text, PACKET_RADIX).map_err(io::Error::other))?;
        if length == 0 {
            return Ok(None);
        }
        let length =
            length.checked_sub(PACKET_HEADER_BYTES).ok_or_else(|| io::Error::other(PROTOCOL))?;
        let mut data = vec![0; length];
        self.output.read_exact(&mut data)?;
        Ok(Some(data))
    }

    fn read_list(&mut self) -> io::Result<Vec<String>> {
        let mut lines = Vec::new();
        while let Some(packet) = self.read_packet()? {
            let line = String::from_utf8(packet).map_err(io::Error::other)?;
            lines.push(line.trim_end_matches('\n').to_owned());
        }
        Ok(lines)
    }

    fn read_status(&mut self, status: &mut String) -> io::Result<()> {
        for line in self.read_list()? {
            if let Some(latest) = line.strip_prefix(STATUS_PREFIX) {
                latest.clone_into(status);
            }
        }
        Ok(())
    }

    fn finish(self) -> Result<String, Failure> {
        let Self { mut child, input, output, errors, .. } = self;
        drop((input, output));
        let group = Pid::from_child(&child);
        let diagnostics = within_limit(group, || settle(group, errors));
        child.wait()?;
        diagnostics?
    }
}

fn within_limit<T>(group: Pid, run: impl FnOnce() -> T) -> Result<T, Failure> {
    let (running, ended) = mpsc::channel::<()>();
    thread::scope(|scope| {
        let watchdog = scope.spawn(move || match ended.recv_timeout(STATUS_RUN_DEADLINE) {
            Err(RecvTimeoutError::Timeout) => kill_group(group).map(|()| true),
            Ok(()) | Err(RecvTimeoutError::Disconnected) => Ok(false),
        });
        let outcome = run();
        drop(running);
        if watchdog.join().map_err(|_| HELPER_FAILED)?? {
            return Err(Failure::TimedOut);
        }
        Ok(outcome)
    })
}

fn settle(group: Pid, errors: Diagnostics) -> Result<String, Failure> {
    let ended = WaitIdOptions::EXITED | WaitIdOptions::NOWAIT;
    retry_on_intr(|| waitid(WaitId::Pid(group), ended))?;
    kill_group(group)?;
    let (diagnostics, _) = errors.join().map_err(|_| HELPER_FAILED)??;
    Ok(String::from_utf8_lossy(&diagnostics).trim().to_owned())
}

fn kill_group(group: Pid) -> io::Result<()> {
    match kill_process_group(group, Signal::KILL) {
        Ok(()) | Err(Errno::SRCH | Errno::PERM) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn decode(label: &str, content: &[u8]) -> Option<Vec<u8>> {
    let (encoding, mark) =
        if MARKED_ENCODINGS.iter().any(|marked| label.eq_ignore_ascii_case(marked)) {
            Encoding::for_bom(content).filter(|(encoding, _)| *encoding != UTF_8)?
        } else {
            (Encoding::for_label(label.as_bytes())?, 0)
        };
    encoding
        .decode_without_bom_handling_and_without_replacement(&content[mark..])
        .map(|text| text.into_owned().into_bytes())
}

fn optional<T>(value: Result<T, git2::Error>) -> Result<Option<T>, git2::Error> {
    match value {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn utf8(path: &Path) -> Result<&str, &'static str> {
    path.to_str().ok_or(PATH_NOT_UTF8)
}

fn expand(command: &str, path: &str) -> String {
    let quoted = format!("'{}'", path.replace('\'', "'\\''"));
    let parts: Vec<_> = command.split("%%").map(|part| part.replace("%f", &quoted)).collect();
    parts.join("%")
}
