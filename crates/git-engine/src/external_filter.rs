use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::io::{self, BufReader, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use git2::{AttrCheckFlags, Config, FilterDirection, Oid, Repository};
use rustix::io::{Errno, retry_on_intr};
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
use shared_errors::Error;

use crate::capped_output::read_capped_output;
use crate::checkout_filters::spawn_filter;
use crate::git_environment::{GitEnvironmentPolicy, process_cancelled};
use crate::lfs_pointer::{pointer_of, stored_content};
use crate::open_change::{IndexLock, is_ending};
use crate::repository::git_err;
use crate::worktree_encoding::{decode, encode, is_default};

const OPERATION: &str = "clean_filter";
const INDEX_OPERATION: &str = "index_write";
const FILTER_SECTION: &str = "filter";
const CLEAN: &str = "clean";
const SMUDGE: &str = "smudge";
const LFS_PROGRAM: &str = "git-lfs";
const LFS_WORDS: [&str; 5] = [CLEAN, SMUDGE, "filter-process", "--", PATH_PLACEHOLDER];
const LFS_CONFIG_FILE: &str = ".lfsconfig";
const LFS_OWN_RULES: &str = "^lfs\\.(extension\\.|fetchinclude$|fetchexclude$)";
const PROCESS: &str = "process";
const REQUIRED: &str = "required";
const MAX_FILTERED_BYTES: usize = 1024 * 1024 * 1024;
const MAX_DIAGNOSTIC_BYTES: usize = 4096;
const QUOTE: u8 = b'\'';
const QUOTED_QUOTE: &[u8] = b"'\\''";
const ESCAPED_PERCENT: &str = "%%";
const PATH_PLACEHOLDER: &str = "%f";
const PERCENT: u8 = b'%';
const WAIT_STEP: Duration = Duration::from_millis(20);
const COMPARE_IDLE_LIMIT: Duration = Duration::from_secs(60);
const WRITE_IDLE_LIMIT: Duration = Duration::from_secs(10 * 60);
const MAX_PACKET_BYTES: usize = 65_516;
const PACKET_HEADER_BYTES: usize = 4;
const PACKET_RADIX: u32 = 16;
const FLUSH_PACKET: &[u8] = b"0000";
const CLIENT_GREETING: [&str; 2] = ["git-filter-client", "version=2"];
const SERVER_GREETING: [&str; 2] = ["git-filter-server", "version=2"];
const CAPABILITY_PREFIX: &str = "capability=";
const COMMAND_PREFIX: &str = "command=";
const PATH_PREFIX: &str = "pathname=";
const STATUS_PREFIX: &str = "status=";
const STATUS_DELAYED: &str = "delayed";
const DELAY: &str = "delay";
const CAN_DELAY: &[u8] = b"can-delay=1";
const LIST_AVAILABLE: &[u8] = b"command=list_available_blobs";
const MAY_DELAY: bool = true;
const LINE_END: u8 = b'\n';
const PROCESS_KEYS: &str = "^filter\\..*\\.process$";
const NOT_DELIVERED: &str = "the filter process did not deliver the content it delayed";
const STATUS_SUCCESS: &str = "success";
const STATUS_ERROR: &str = "error";
const STATUS_ABORT: &str = "abort";
const NOT_CONFIGURED: &str = "no command is configured";
const NO_PIPES: &str = "the filter has no pipes";
const NOT_CAPABLE: &str = "the filter process does not offer this";
const PROTOCOL: &str = "the filter process broke the protocol";
const TOO_LARGE: &str = "the filter output exceeds its bound";
const CANCELLED: &str = "the filter was cancelled";
const WRONG_ENCODING: &str = "the working-tree-encoding is unknown or does not fit the content";
const TIMED_OUT: &str = "the filter made no progress in time";
const HELPER_FAILED: &str = "a filter helper thread failed";

#[derive(Clone)]
enum Failure {
    TimedOut,
    Cancelled,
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
            Self::Cancelled => CANCELLED,
            Self::Filter(reason) => reason,
        }
    }
}

type Diagnostics = JoinHandle<io::Result<(Vec<u8>, bool)>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FilterUse {
    Compare,
    Add,
    Checkout,
    Stash,
}

impl FilterUse {
    fn smudges(self) -> bool {
        matches!(self, Self::Checkout | Self::Stash)
    }

    fn stores(self) -> bool {
        matches!(self, Self::Add | Self::Stash)
    }
}

pub(crate) type Checkpoint<'a> = &'a dyn Fn() -> Result<(), Error>;

thread_local! {
    static CANCELLATION: RefCell<Option<Cancellation>> = const { RefCell::new(None) };
    static FINISHING: Cell<bool> = const { Cell::new(false) };
}

pub type Cancellation = Rc<dyn Fn() -> Result<(), Error>>;

struct RestoreCancellation(Option<Cancellation>);

impl Drop for RestoreCancellation {
    fn drop(&mut self) {
        CANCELLATION.set(self.0.take());
    }
}

pub fn with_cancellation<T>(cancellation: Cancellation, run: impl FnOnce() -> T) -> T {
    let _restore = RestoreCancellation(CANCELLATION.replace(Some(cancellation)));
    run()
}

struct RestoreFinishing(bool);

impl Drop for RestoreFinishing {
    fn drop(&mut self) {
        FINISHING.set(self.0);
    }
}

pub(crate) fn finishing<T>(run: impl FnOnce() -> T) -> T {
    let _restore = RestoreFinishing(FINISHING.replace(true));
    run()
}

pub(crate) fn cancellation() -> Result<(), Error> {
    if FINISHING.get() {
        return Ok(());
    }
    if is_ending() || process_cancelled() {
        return Err(cancelled());
    }
    match CANCELLATION.with_borrow(Clone::clone) {
        Some(cancellation) => cancellation(),
        None => Ok(()),
    }
}

fn cancelled() -> Error {
    Error::Git { operation: OPERATION, detail: CANCELLED.to_owned() }
}

pub(crate) fn cancelled_by(flag: &AtomicBool) -> impl Fn() -> Result<(), Error> {
    move || {
        if flag.load(Ordering::Relaxed) {
            return Err(cancelled());
        }
        Ok(())
    }
}

pub(crate) fn commit_index(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    lock: IndexLock,
) -> Result<(), Error> {
    let mut written = false;
    let committed = with_clean_filters(repo, environment, || {
        lock.commit().map_err(|error| git_err(INDEX_OPERATION, error))?;
        written = true;
        Ok(())
    });
    match committed {
        Err(error) if written => {
            tracing::warn!(%error, "a filter failed after the index was written");
            Ok(())
        }
        committed => committed,
    }
}

pub(crate) fn with_clean_filters<T>(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    run: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    with_filters(repo, environment, FilterUse::Compare, &|| Ok(()), run)
}

pub(crate) fn with_filters<T>(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    filter_use: FilterUse,
    checkpoint: Checkpoint<'_>,
    run: impl FnOnce() -> Result<T, Error>,
) -> Result<T, Error> {
    with_filter_session(repo, environment, filter_use, checkpoint, |_| run())
}

pub(crate) fn with_filter_session<T>(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    filter_use: FilterUse,
    checkpoint: Checkpoint<'_>,
    run: impl FnOnce(&FilterSession<'_>) -> Result<T, Error>,
) -> Result<T, Error> {
    let config = crate::git_environment::readable_repo_config(repo, OPERATION)?;
    let limits = Limits {
        checkpoint,
        stopped: Cell::new(None),
        progress: Arc::default(),
        idle: match filter_use {
            FilterUse::Compare => COMPARE_IDLE_LIMIT,
            FilterUse::Add | FilterUse::Checkout | FilterUse::Stash => WRITE_IDLE_LIMIT,
        },
    };
    let session = FilterSession(RefCell::new(Filters {
        repo,
        environment,
        filter_use,
        limits,
        config,
        processes: BTreeMap::new(),
        early: Early::default(),
        own_lfs_rules: Cell::new(None),
    }));
    let outcome = git2::with_external_filter(
        &mut |direction: FilterDirection,
              driver: Option<&str>,
              encoding: Option<&str>,
              path: &Path,
              input: &[u8]| {
            session.0.borrow_mut().filter(direction, driver, encoding, path, input)
        },
        || run(&session),
    )
    .map_err(|error| git_err(OPERATION, error))?;
    let Filters { processes, limits, .. } = session.0.into_inner();
    let finished: Vec<_> = processes.into_values().map(|process| process.finish(&limits)).collect();
    if let Some(stopped) = limits.stopped.take() {
        return Err(stopped);
    }
    for exit in finished {
        exit.map_err(|failure| Error::Git {
            operation: OPERATION,
            detail: failure.reason().to_owned(),
        })?;
    }
    outcome
}

struct Limits<'a> {
    checkpoint: Checkpoint<'a>,
    stopped: Cell<Option<Error>>,
    progress: Arc<AtomicU64>,
    idle: Duration,
}

impl Limits<'_> {
    fn is_cancelled(&self) -> bool {
        let stopped = match self.stopped.take() {
            Some(stopped) => Some(stopped),
            None => cancellation().and_then(|()| (self.checkpoint)()).err(),
        };
        let cancelled = stopped.is_some();
        self.stopped.set(stopped);
        cancelled
    }

    fn watch(&self, group: Pid, ended: &Receiver<()>) -> io::Result<Option<Failure>> {
        let mut seen = self.progress.load(Ordering::Relaxed);
        let mut moved = Instant::now();
        while matches!(ended.recv_timeout(WAIT_STEP), Err(RecvTimeoutError::Timeout)) {
            let progress = self.progress.load(Ordering::Relaxed);
            if progress != seen {
                (seen, moved) = (progress, Instant::now());
            }
            let stopped = if self.is_cancelled() {
                Failure::Cancelled
            } else if moved.elapsed() >= self.idle {
                Failure::TimedOut
            } else {
                continue;
            };
            return kill_group(group).map(|()| Some(stopped));
        }
        Ok(None)
    }
}

struct Counted<S> {
    stream: S,
    progress: Arc<AtomicU64>,
}

impl<S> Counted<S> {
    fn count(&self, bytes: usize) {
        self.progress.fetch_add(bytes as u64, Ordering::Relaxed);
    }
}

impl<S: Read> Read for Counted<S> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let read = self.stream.read(buffer)?;
        self.count(read);
        Ok(read)
    }
}

impl<S: Write> Write for Counted<S> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.stream.write(bytes)?;
        self.count(written);
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

pub(crate) struct FilterSession<'a>(RefCell<Filters<'a>>);

impl FilterSession<'_> {
    pub(crate) fn request_early(
        &self,
        repo: &Repository,
        targets: &[(PathBuf, Oid)],
    ) -> Result<(), Error> {
        let filter_error = |error| git_err(OPERATION, error);
        if !self.0.borrow().has_processes().map_err(filter_error)? {
            return Ok(());
        }
        self.0.borrow_mut().early.collecting = true;
        for (path, id) in targets {
            let driver = repo
                .get_attr_bytes(path, FILTER_SECTION, AttrCheckFlags::FILE_THEN_INDEX)
                .map_err(filter_error)?;
            if driver.is_none() {
                continue;
            }
            let blob = repo.find_blob(*id).map_err(filter_error)?;
            repo.filter_to_worktree(path, &blob).map_err(filter_error)?;
        }
        let mut filters = self.0.borrow_mut();
        filters.early.collecting = false;
        filters.collect_delayed().map_err(filter_error)
    }
}

#[derive(Default)]
struct Early {
    collecting: bool,
    directory: Option<tempfile::TempDir>,
    saved: HashMap<PathBuf, Option<PathBuf>>,
    delayed: BTreeMap<String, BTreeMap<PathBuf, Driver>>,
}

struct Driver {
    name: String,
    required: bool,
}

impl Driver {
    fn settle(
        &self,
        action: &str,
        filtered: Result<Vec<u8>, Failure>,
    ) -> Result<Option<Vec<u8>>, git2::Error> {
        match filtered {
            Ok(content) => Ok(Some(content)),
            Err(Failure::Filter(_)) if !self.required => Ok(None),
            Err(failure) => Err(git2::Error::from_str(&format!(
                "{action} filter '{}' failed: {}",
                self.name,
                failure.reason()
            ))),
        }
    }
}

enum Answer {
    Content(Vec<u8>),
    Delayed,
}

struct Filters<'a> {
    repo: &'a Repository,
    environment: GitEnvironmentPolicy,
    filter_use: FilterUse,
    limits: Limits<'a>,
    config: Config,
    processes: BTreeMap<String, Filter>,
    early: Early,
    own_lfs_rules: Cell<Option<bool>>,
}

impl Filters<'_> {
    fn filter(
        &mut self,
        direction: FilterDirection,
        driver: Option<&str>,
        encoding: Option<&str>,
        path: &Path,
        input: &[u8],
    ) -> Result<Option<Vec<u8>>, git2::Error> {
        if self.limits.is_cancelled() {
            return Err(git2::Error::from_str(CANCELLED));
        }
        let encoding =
            encoding.filter(|label| !label.is_empty() && !is_default(label) && !input.is_empty());
        let wrong_encoding = |label: &str| {
            git2::Error::from_str(&format!("{}: '{label}': {WRONG_ENCODING}", path.display()))
        };
        if direction == FilterDirection::Smudge {
            if !self.filter_use.smudges() {
                return Ok(None);
            }
            let encoded = encoding
                .map(|label| encode(label, input).ok_or_else(|| wrong_encoding(label)))
                .transpose()?;
            let content = match &encoded {
                Some(encoded) => encoded,
                None => input,
            };
            let smudged = match driver {
                Some(driver) => self.apply(driver, direction, path, content)?,
                None => None,
            };
            return Ok(smudged.or(encoded));
        }
        let cleaned = match driver {
            Some(driver) => self.apply(driver, direction, path, input)?,
            None => None,
        };
        let Some(label) = encoding else {
            return Ok(cleaned);
        };
        let content = match &cleaned {
            Some(cleaned) => cleaned,
            None => input,
        };
        match decode(label, content) {
            Some(decoded) => Ok(Some(decoded)),
            None if self.filter_use.stores() => Err(wrong_encoding(label)),
            None => Ok(cleaned),
        }
    }

    fn apply(
        &mut self,
        driver: &str,
        direction: FilterDirection,
        path: &Path,
        input: &[u8],
    ) -> Result<Option<Vec<u8>>, git2::Error> {
        if direction == FilterDirection::Smudge
            && let Some(saved) = self.early.saved.remove(path)
        {
            return saved.map(take_file).transpose();
        }
        let action = action(direction);
        let key = |name: &str| format!("{FILTER_SECTION}.{driver}.{name}");
        let required = optional(self.config.get_bool(&key(REQUIRED)))? == Some(true);
        let process = optional(self.config.get_string(&key(PROCESS)))?;
        let command = optional(self.config.get_string(&key(action)))?;
        let configured = process.as_deref().or(command.as_deref());
        let built_in = match configured {
            Some(command) if self.is_lfs(command)? => self.apply_lfs(direction, input).transpose(),
            _ => None,
        };
        let driver = Driver { name: driver.to_owned(), required };
        if self.early.collecting {
            return match (built_in, process) {
                (None, Some(process)) if !process.is_empty() => {
                    self.apply_early(process, driver, path, input).map(|()| None)
                }
                _ => Ok(None),
            };
        }
        let filtered = match (built_in, process, command) {
            (Some(filtered), ..) => filtered,
            (None, Some(process), _) if !process.is_empty() => {
                self.apply_in_process(&process, action, path, input)
            }
            (None, None, Some(command)) if !command.is_empty() => {
                self.apply_once(&command, path, input)
            }
            _ => Err(NOT_CONFIGURED.into()),
        };
        driver.settle(action, filtered)
    }

    fn has_processes(&self) -> Result<bool, git2::Error> {
        Ok(self.config.entries(Some(PROCESS_KEYS))?.next().transpose()?.is_some())
    }

    fn apply_early(
        &mut self,
        command: String,
        driver: Driver,
        path: &Path,
        input: &[u8],
    ) -> Result<(), git2::Error> {
        let answer =
            self.exchange(&command, |process| process.apply(SMUDGE, path, input, MAY_DELAY));
        let content = match answer {
            Ok(Answer::Delayed) => {
                self.early.delayed.entry(command).or_default().insert(path.to_path_buf(), driver);
                return Ok(());
            }
            Ok(Answer::Content(content)) => Ok(content),
            Err(failure) => Err(failure),
        };
        let content = driver.settle(SMUDGE, content)?;
        self.save(path.to_path_buf(), content)
    }

    fn collect_delayed(&mut self) -> Result<(), git2::Error> {
        for (command, mut waiting) in std::mem::take(&mut self.early.delayed) {
            while !waiting.is_empty() {
                let (available, failure) = match self.exchange(&command, Filter::available) {
                    Ok(available) if !available.is_empty() => (available, None),
                    Ok(_) => (Vec::new(), Some(Failure::from(NOT_DELIVERED))),
                    Err(failure) => (Vec::new(), Some(failure)),
                };
                if let Some(failure) = failure {
                    for (path, driver) in std::mem::take(&mut waiting) {
                        let content = driver.settle(SMUDGE, Err(failure.clone()))?;
                        self.save(path, content)?;
                    }
                }
                for path in available {
                    let Some(driver) = waiting.remove(&path) else {
                        return Err(git2::Error::from_str(PROTOCOL));
                    };
                    let content = self.apply_in_process(&command, SMUDGE, &path, &[]);
                    let content = driver.settle(SMUDGE, content)?;
                    self.save(path, content)?;
                }
            }
        }
        Ok(())
    }

    fn save(&mut self, path: PathBuf, content: Option<Vec<u8>>) -> Result<(), git2::Error> {
        let file = match content {
            Some(content) => {
                let directory = match self.early.directory.take() {
                    Some(directory) => directory,
                    None => tempfile::tempdir_in(self.repo.path()).map_err(file_failure)?,
                };
                let file = directory.path().join(self.early.saved.len().to_string());
                self.early.directory = Some(directory);
                std::fs::write(&file, content).map_err(file_failure)?;
                Some(file)
            }
            None => None,
        };
        self.early.saved.insert(path, file);
        Ok(())
    }

    fn is_lfs(&self, command: &str) -> Result<bool, git2::Error> {
        let mut words = command.split_whitespace();
        let named = words.next().is_some_and(|program| Path::new(program).ends_with(LFS_PROGRAM))
            && words.all(|word| LFS_WORDS.contains(&word));
        Ok(named && !self.has_own_lfs_rules()?)
    }

    fn has_own_lfs_rules(&self) -> Result<bool, git2::Error> {
        if let Some(known) = self.own_lfs_rules.get() {
            return Ok(known);
        }
        let tracked = self.repo.workdir().map(|root| root.join(LFS_CONFIG_FILE));
        let mut found = self.config.entries(Some(LFS_OWN_RULES))?.next().is_some();
        if let Some(file) = tracked.filter(|file| file.is_file()) {
            found |= Config::open(&file)?.entries(Some(LFS_OWN_RULES))?.next().is_some();
        }
        self.own_lfs_rules.set(Some(found));
        Ok(found)
    }

    fn apply_lfs(
        &self,
        direction: FilterDirection,
        input: &[u8],
    ) -> Result<Option<Vec<u8>>, Failure> {
        Ok(match direction {
            FilterDirection::Clean => Some(pointer_of(self.repo, input, self.filter_use.stores())?),
            FilterDirection::Smudge => stored_content(self.repo, input)?,
        })
    }

    fn counted<S>(&self, stream: S) -> Counted<S> {
        Counted { stream, progress: Arc::clone(&self.limits.progress) }
    }

    fn start(&self, script: &OsStr) -> Result<Filter, Failure> {
        let mut child = spawn_filter(self.repo, self.environment, script)?;
        let (Some(input), Some(output), Some(errors)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(NO_PIPES.into());
        };
        let errors = self.counted(errors);
        Ok(Filter {
            child,
            input: self.counted(input),
            output: BufReader::new(self.counted(output)),
            errors: thread::spawn(move || read_capped_output(errors, MAX_DIAGNOSTIC_BYTES)),
            capabilities: None,
        })
    }

    fn apply_once(&self, command: &str, path: &Path, input: &[u8]) -> Result<Vec<u8>, Failure> {
        let Filter { mut child, input: mut stdin, output, errors, .. } =
            self.start(&expand(command, path))?;
        let group = Pid::from_child(&child);
        let outcome = within_limit(group, &self.limits, || {
            let (written, output) = thread::scope(|scope| {
                let writer = scope.spawn(move || stdin.write_all(input));
                let output = read_capped_output(output, MAX_FILTERED_BYTES);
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

    fn apply_in_process(
        &mut self,
        command: &str,
        action: &str,
        path: &Path,
        input: &[u8],
    ) -> Result<Vec<u8>, Failure> {
        match self.exchange(command, |process| process.apply(action, path, input, !MAY_DELAY))? {
            Answer::Content(content) => Ok(content),
            Answer::Delayed => Err(PROTOCOL.into()),
        }
    }

    fn exchange<T: Send>(
        &mut self,
        command: &str,
        run: impl FnOnce(&mut Filter) -> io::Result<Result<T, &'static str>> + Send,
    ) -> Result<T, Failure> {
        let mut process = match self.processes.remove(command) {
            Some(process) => process,
            None => self.start(OsStr::new(command))?,
        };
        let group = Pid::from_child(&process.child);
        match within_limit(group, &self.limits, || run(&mut process)) {
            Ok(Ok(answer)) => {
                self.processes.insert(command.to_owned(), process);
                answer.map_err(Failure::from)
            }
            Ok(Err(error)) => {
                kill_group(group)?;
                Err(format!("{error}: {}", process.finish(&self.limits)?).into())
            }
            Err(failure) => {
                process.finish(&self.limits)?;
                Err(failure)
            }
        }
    }
}

fn take_file(file: PathBuf) -> Result<Vec<u8>, git2::Error> {
    let content = std::fs::read(&file).map_err(file_failure)?;
    std::fs::remove_file(&file).map_err(file_failure)?;
    Ok(content)
}

fn file_failure(error: io::Error) -> git2::Error {
    git2::Error::from_str(&error.to_string())
}

fn action(direction: FilterDirection) -> &'static str {
    match direction {
        FilterDirection::Clean => CLEAN,
        FilterDirection::Smudge => SMUDGE,
    }
}

struct Filter {
    child: Child,
    input: Counted<ChildStdin>,
    output: BufReader<Counted<ChildStdout>>,
    errors: Diagnostics,
    capabilities: Option<Vec<String>>,
}

impl Filter {
    fn apply(
        &mut self,
        action: &str,
        path: &Path,
        input: &[u8],
        may_delay: bool,
    ) -> io::Result<Result<Answer, &'static str>> {
        if !self.offers(action)? {
            return Ok(Err(NOT_CAPABLE));
        }
        let command = format!("{COMMAND_PREFIX}{action}");
        let name = [PATH_PREFIX.as_bytes(), path.as_os_str().as_bytes()].concat();
        let mut lines = vec![command.as_bytes(), &name];
        if may_delay && self.offers(DELAY)? {
            lines.push(CAN_DELAY);
        }
        self.write_list(&lines)?;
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
                if content.len() > MAX_FILTERED_BYTES {
                    return Err(io::Error::other(TOO_LARGE));
                }
            }
            self.read_status(&mut status)?;
        }
        match status.as_str() {
            STATUS_SUCCESS => Ok(Ok(Answer::Content(content))),
            STATUS_DELAYED if may_delay => Ok(Ok(Answer::Delayed)),
            STATUS_ERROR => Ok(Err(STATUS_ERROR)),
            STATUS_ABORT => {
                if let Some(offered) = &mut self.capabilities {
                    offered.retain(|name| name != action);
                }
                Ok(Err(STATUS_ABORT))
            }
            _ => Err(io::Error::other(PROTOCOL)),
        }
    }

    fn offers(&mut self, action: &str) -> io::Result<bool> {
        let capabilities = match self.capabilities.take() {
            Some(capabilities) => capabilities,
            None => self.greet()?,
        };
        let offered = capabilities.iter().any(|capability| capability == action);
        self.capabilities = Some(capabilities);
        Ok(offered)
    }

    fn available(&mut self) -> io::Result<Result<Vec<PathBuf>, &'static str>> {
        self.write_list(&[LIST_AVAILABLE])?;
        let paths = self
            .read_lines()?
            .iter()
            .filter_map(|line| line.strip_prefix(PATH_PREFIX.as_bytes()))
            .map(|path| PathBuf::from(OsStr::from_bytes(path)))
            .collect();
        let mut status = String::new();
        self.read_status(&mut status)?;
        Ok(if status == STATUS_SUCCESS { Ok(paths) } else { Err(NOT_DELIVERED) })
    }

    fn greet(&mut self) -> io::Result<Vec<String>> {
        self.write_list(&CLIENT_GREETING.map(str::as_bytes))?;
        if self.read_list()? != SERVER_GREETING {
            return Err(io::Error::other(PROTOCOL));
        }
        let offered = [CLEAN, SMUDGE, DELAY].map(|action| format!("{CAPABILITY_PREFIX}{action}"));
        self.write_list(&offered.each_ref().map(String::as_bytes))?;
        Ok(self
            .read_list()?
            .iter()
            .filter_map(|line| line.strip_prefix(CAPABILITY_PREFIX).map(str::to_owned))
            .collect())
    }

    fn write_packet(&mut self, data: &[u8]) -> io::Result<()> {
        let mut packet = format!("{:04x}", data.len() + PACKET_HEADER_BYTES).into_bytes();
        packet.extend_from_slice(data);
        self.input.write_all(&packet)
    }

    fn write_list(&mut self, lines: &[&[u8]]) -> io::Result<()> {
        for line in lines {
            self.write_packet(&[*line, b"\n"].concat())?;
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

    fn read_lines(&mut self) -> io::Result<Vec<Vec<u8>>> {
        let mut lines = Vec::new();
        while let Some(mut packet) = self.read_packet()? {
            if packet.last() == Some(&LINE_END) {
                packet.pop();
            }
            lines.push(packet);
        }
        Ok(lines)
    }

    fn read_list(&mut self) -> io::Result<Vec<String>> {
        let lines = self.read_lines()?.into_iter();
        lines.map(|line| String::from_utf8(line).map_err(io::Error::other)).collect()
    }

    fn read_status(&mut self, status: &mut String) -> io::Result<()> {
        for line in self.read_list()? {
            if let Some(latest) = line.strip_prefix(STATUS_PREFIX) {
                latest.clone_into(status);
            }
        }
        Ok(())
    }

    fn finish(self, limits: &Limits<'_>) -> Result<String, Failure> {
        let Self { mut child, input, output, errors, .. } = self;
        drop((input, output));
        let group = Pid::from_child(&child);
        let diagnostics = within_limit(group, limits, || settle(group, errors));
        child.wait()?;
        diagnostics?
    }
}

fn within_limit<T: Send>(
    group: Pid,
    limits: &Limits<'_>,
    run: impl FnOnce() -> T + Send,
) -> Result<T, Failure> {
    thread::scope(|scope| {
        let (running, ended) = mpsc::channel::<()>();
        let runner = scope.spawn(move || {
            let _running = running;
            run()
        });
        let stopped = limits.watch(group, &ended);
        let outcome = runner.join().map_err(|_| HELPER_FAILED)?;
        match stopped? {
            Some(stopped) => Err(stopped),
            None => Ok(outcome),
        }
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

fn optional<T>(value: Result<T, git2::Error>) -> Result<Option<T>, git2::Error> {
    match value {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn expand(command: &str, path: &Path) -> OsString {
    let mut quoted = vec![QUOTE];
    for byte in path.as_os_str().as_bytes() {
        if *byte == QUOTE {
            quoted.extend_from_slice(QUOTED_QUOTE);
        } else {
            quoted.push(*byte);
        }
    }
    quoted.push(QUOTE);
    let parts: Vec<_> = command
        .split(ESCAPED_PERCENT)
        .map(|part| {
            let pieces: Vec<_> = part.split(PATH_PLACEHOLDER).map(str::as_bytes).collect();
            pieces.join(quoted.as_slice())
        })
        .collect();
    OsString::from_vec(parts.join(&PERCENT))
}

#[cfg(test)]
#[path = "../tests/unit/external_filter.rs"]
mod tests;
