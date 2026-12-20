use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use git2::{ObjectType, Oid, Repository};
use rustix::fs::{OFlags, fcntl_getfl, fcntl_setfl};
use rustix::io::Errno;
use rustix::process::{Pid, Signal, WaitId, WaitIdOptions, kill_process_group, waitid};
use shared_errors::Error;

use crate::git_environment::spawn_error;
use crate::validation::is_canonical_oid_hex;

const OPERATION: &str = "history_topology";
const MAX_OBJECT: u64 = 8 * 1024 * 1024;
const MAX_LINE: usize = MAX_OBJECT as usize;
const MAX_PARENTS: usize = MAX_LINE / 48;
const MAX_STDERR: usize = 8192;
const FINAL_DRAIN_ROUNDS: usize = MAX_STDERR + 1;
const STDERR_TRUNCATED: &str = " [stderr truncated]";
const STDERR_LIMIT_EXCEEDED: &str = "history metadata stderr limit exceeded";
const IMAGE_MAGIC_BYTES: usize = 4;
#[cfg(target_os = "macos")]
const NATIVE_IMAGE_MAGIC: &[[u8; IMAGE_MAGIC_BYTES]] = &[
    [0xfe, 0xed, 0xfa, 0xce],
    [0xfe, 0xed, 0xfa, 0xcf],
    [0xce, 0xfa, 0xed, 0xfe],
    [0xcf, 0xfa, 0xed, 0xfe],
    [0xca, 0xfe, 0xba, 0xbe],
    [0xca, 0xfe, 0xba, 0xbf],
];
#[cfg(not(target_os = "macos"))]
const NATIVE_IMAGE_MAGIC: &[[u8; IMAGE_MAGIC_BYTES]] = &[[0x7f, b'E', b'L', b'F']];
const CHUNK: usize = 8192;
const IO_ROUNDS: usize = 32;
const POLL: Duration = Duration::from_millis(2);
const BUDGET: Duration = Duration::from_secs(120);
const CONFIG: [&str; 7] = [
    "core.commitGraph=true",
    "credential.helper=",
    "credential.interactive=false",
    "core.hooksPath=/dev/null",
    "protocol.allow=never",
    "gc.auto=0",
    "maintenance.auto=false",
];

#[cfg(target_os = "macos")]
const GIT_LOCATIONS: &[&str] = &[
    "/opt/homebrew/bin/git",
    "/usr/local/bin/git",
    "/Library/Developer/CommandLineTools/usr/bin/git",
    "/Applications/Xcode.app/Contents/Developer/usr/bin/git",
];
#[cfg(not(target_os = "macos"))]
const GIT_LOCATIONS: &[&str] = &["/usr/bin/git", "/usr/local/bin/git", "/bin/git"];

pub(super) fn executable() -> Result<Option<PathBuf>, Error> {
    let mut candidates = Vec::new();
    if let Some(path) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&path).filter(|path| path.is_absolute()) {
            candidates.push(directory.join("git"));
        }
    }
    candidates.extend(GIT_LOCATIONS.iter().map(PathBuf::from));
    discover_executable(candidates.iter().map(PathBuf::as_path))
}
fn discover_executable<'a>(
    paths: impl Iterator<Item = &'a Path>,
) -> Result<Option<PathBuf>, Error> {
    for path in paths {
        if !path.is_absolute() {
            continue;
        }
        #[cfg(target_os = "macos")]
        if path == Path::new("/usr/bin/git") {
            continue;
        }
        let metadata = match std::fs::metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(fault(error)),
        };
        if metadata.is_file() && metadata.permissions().mode() & 0o111 != 0 {
            let canonical = std::fs::canonicalize(path).map_err(fault)?;
            #[cfg(target_os = "macos")]
            if canonical == Path::new("/usr/bin/git") {
                continue;
            }
            match image_kind(&canonical)? {
                ImageKind::Native => return Ok(Some(canonical)),
                ImageKind::Foreign | ImageKind::Unreadable => continue,
            }
        }
    }
    Ok(None)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ImageKind {
    Native,
    Foreign,
    Unreadable,
}

fn image_kind(path: &Path) -> Result<ImageKind, Error> {
    let mut magic = [0u8; IMAGE_MAGIC_BYTES];
    match std::fs::File::open(path).and_then(|mut file| file.read_exact(&mut magic)) {
        Ok(()) if NATIVE_IMAGE_MAGIC.contains(&magic) => Ok(ImageKind::Native),
        Ok(()) => Ok(ImageKind::Foreign),
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => Ok(ImageKind::Foreign),
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            Ok(ImageKind::Unreadable)
        }
        Err(error) => Err(fault(error)),
    }
}

pub(super) struct Topology {
    pub timestamp: i64,
    pub parents: Vec<Oid>,
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}
fn fault(error: impl std::fmt::Display) -> Error {
    Error::Git { operation: OPERATION, detail: error.to_string() }
}
fn present(path: &Path) -> Result<bool, Error> {
    match std::fs::metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(fault(error)),
    }
}
pub(super) fn eligible(repo: &Repository, shallow: bool) -> Result<bool, Error> {
    if shallow
        || present(&repo.commondir().join("info/grafts"))?
        || present(&repo.commondir().join("shallow"))?
    {
        return Ok(false);
    }
    Ok(present(&repo.commondir().join("objects/info/commit-graph"))?
        || present(&repo.commondir().join("objects/info/commit-graphs/commit-graph-chain"))?)
}

fn oid(value: &str) -> Result<Oid, Error> {
    if !is_canonical_oid_hex(value) {
        return Err(invalid("history topology contains an invalid object ID"));
    }
    crate::validation::parse_oid(value).map_err(fault)
}
fn parse_topology(line: &[u8]) -> Result<(Oid, Topology), Error> {
    let line = std::str::from_utf8(line).map_err(fault)?;
    let mut fields = line.split(' ');
    let timestamp = fields
        .next()
        .ok_or_else(|| invalid("history timestamp missing"))?
        .parse::<i64>()
        .map_err(|_| invalid("history timestamp invalid"))?;
    let id = oid(fields.next().ok_or_else(|| invalid("history object ID missing"))?)?;
    let mut parents = Vec::new();
    let mut seen = HashSet::new();
    for field in fields {
        if parents.len() >= MAX_PARENTS {
            return Err(invalid("history parent limit exceeded"));
        }
        let parent = oid(field)?;
        if parent == id || !seen.insert(parent) {
            return Err(invalid("history parent identity invalid"));
        }
        parents.push(parent);
    }
    Ok((id, Topology { timestamp, parents }))
}
fn parse_size(line: &[u8]) -> Result<Oid, Error> {
    let fields = std::str::from_utf8(line).map_err(fault)?.split(' ').collect::<Vec<_>>();
    if fields.len() != 3 || fields[1] != "commit" {
        return Err(invalid("history object is missing or is not a commit"));
    }
    let id = oid(fields[0])?;
    let bytes = fields[2].parse::<u64>().map_err(|_| invalid("history object size invalid"))?;
    if bytes > MAX_OBJECT {
        return Err(invalid("history commit exceeds the bounded batch payload"));
    }
    Ok(id)
}

pub(super) fn read<C>(
    repo: &Repository,
    tips: &[Oid],
    checkpoint: &mut C,
    program: &Path,
) -> Result<HashMap<Oid, Topology>, Error>
where
    C: FnMut() -> Result<(), Error>,
{
    let git_directory = crate::repository::subprocess_git_directory(repo)?;
    read_with_program(&git_directory, repo.workdir(), tips, checkpoint, program)
}
fn read_with_program<C>(
    directory: &Path,
    worktree: Option<&Path>,
    tips: &[Oid],
    checkpoint: &mut C,
    program: &Path,
) -> Result<HashMap<Oid, Topology>, Error>
where
    C: FnMut() -> Result<(), Error>,
{
    Ok(read_ordered(directory, worktree, tips, None, checkpoint, program)?.1)
}
pub(super) fn read_prefix<C>(
    repo: &Repository,
    tips: &[Oid],
    rows: usize,
    checkpoint: &mut C,
    program: &Path,
) -> Result<(Vec<Oid>, HashMap<Oid, Topology>), Error>
where
    C: FnMut() -> Result<(), Error>,
{
    let git_directory = crate::repository::subprocess_git_directory(repo)?;
    read_ordered(&git_directory, repo.workdir(), tips, Some(rows), checkpoint, program)
}
fn read_ordered<C>(
    directory: &Path,
    worktree: Option<&Path>,
    tips: &[Oid],
    limit: Option<usize>,
    checkpoint: &mut C,
    program: &Path,
) -> Result<(Vec<Oid>, HashMap<Oid, Topology>), Error>
where
    C: FnMut() -> Result<(), Error>,
{
    let mut metadata = HashMap::new();
    let mut order = Vec::new();
    let limit = limit.map(|rows| rows.to_string());
    let mut args = vec!["rev-list", "--timestamp", "--parents"];
    if let Some(rows) = &limit {
        args.extend(["--date-order", "-n", rows.as_str()]);
    }
    args.push("--stdin");
    stream(program, directory, worktree, &args, tips.iter().copied(), checkpoint, |line| {
        let (id, entry) = parse_topology(line)?;
        order.push(id);
        if metadata.insert(id, entry).is_some() {
            return Err(invalid("duplicate history topology object"));
        }
        Ok(())
    })?;
    if limit.is_none() {
        for tip in tips {
            if !metadata.contains_key(tip) {
                return Err(invalid("history topology omitted captured tip"));
            }
        }
        for entry in metadata.values() {
            checkpoint()?;
            if entry.parents.iter().any(|parent| !metadata.contains_key(parent)) {
                return Err(invalid("history topology omitted a parent"));
            }
        }
        let mut checked = HashSet::new();
        stream(
            program,
            directory,
            worktree,
            &["cat-file", "--batch-check=%(objectname) %(objecttype) %(objectsize)"],
            order.iter().copied(),
            checkpoint,
            |line| {
                let id = parse_size(line)?;
                if !metadata.contains_key(&id) || !checked.insert(id) {
                    return Err(invalid("history object validation identity mismatch"));
                }
                Ok(())
            },
        )?;
        if checked.len() != metadata.len() {
            return Err(invalid("history object validation is incomplete"));
        }
    }
    checkpoint()?;
    Ok((order, metadata))
}

pub(super) fn parent_fingerprint(parents: &[Oid]) -> Result<Oid, Error> {
    let mut bytes = Vec::with_capacity(parents.len() * 20);
    for parent in parents {
        bytes.extend_from_slice(parent.as_bytes());
    }
    Oid::hash_object(ObjectType::Blob, &bytes).map_err(fault)
}
pub(super) fn validate_object(
    id: Oid,
    bytes: &[u8],
    timestamp: i64,
    parents: &[Oid],
    expected_time: Option<i64>,
    expected_parents: Oid,
) -> Result<(), Error> {
    if parent_fingerprint(parents)? != expected_parents
        || expected_time != Some(timestamp)
        || Oid::hash_object_ext(ObjectType::Commit, bytes, id.object_format()).map_err(fault)? != id
    {
        return Err(invalid("history cached topology does not match commit object"));
    }
    Ok(())
}
fn nonblocking(fd: impl AsFd) -> Result<(), Error> {
    let flags = fcntl_getfl(&fd).map_err(fault)?;
    fcntl_setfl(&fd, flags | OFlags::NONBLOCK).map_err(fault)
}
fn pid(child: &Child) -> Result<Pid, Error> {
    i32::try_from(child.id())
        .ok()
        .and_then(Pid::from_raw)
        .ok_or_else(|| invalid("invalid history process ID"))
}
fn signal_history_group(group: Pid) -> Result<(), Error> {
    match kill_process_group(group, Signal::KILL) {
        Ok(()) | Err(Errno::SRCH) => Ok(()),
        #[cfg(target_os = "macos")]
        Err(Errno::PERM) if retained_zombie_only(group)? => Ok(()),
        Err(error) => Err(fault(error)),
    }
}

#[cfg(any(target_os = "macos", test))]
fn sole_retained_member(group: Pid, bytes: i32, members: &[i32]) -> bool {
    bytes == std::mem::size_of::<i32>() as i32
        && members.first() == Some(&group.as_raw_nonzero().get())
}

#[cfg(target_os = "macos")]
fn retained_zombie_only(group: Pid) -> Result<bool, Error> {
    const PROC_PGRP_ONLY: u32 = 2;
    if waitid(
        WaitId::Pid(group),
        WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
    )
    .map_err(fault)?
    .is_none()
    {
        return Ok(false);
    }
    let mut members = [0_i32; 2];
    let size = i32::try_from(std::mem::size_of_val(&members)).map_err(fault)?;
    let group_id = u32::try_from(group.as_raw_nonzero().get()).map_err(fault)?;
    // The unreaped leader pins the PGID; only its sole membership permits
    // accepting Darwin's zombie-only EPERM. See NGG-21.
    let bytes =
        unsafe { libc::proc_listpids(PROC_PGRP_ONLY, group_id, members.as_mut_ptr().cast(), size) };
    if bytes < 0 {
        return Err(fault(std::io::Error::last_os_error()));
    }
    Ok(sole_retained_member(group, bytes, &members))
}

fn cleanup(
    child: &mut Child,
    signal_group: impl FnOnce(Pid) -> Result<(), Error>,
) -> Result<(), Error> {
    let signal = signal_group(pid(child)?);
    let fallback = if signal.is_err() { child.kill().map_err(fault) } else { Ok(()) };
    let reaped = child.wait().map_err(fault);
    match (signal, fallback, reaped) {
        (Ok(()), Ok(()), Ok(_)) => Ok(()),
        (signal, fallback, reaped) => Err(fault(format!(
            "history process cleanup: group={signal:?}; child={fallback:?}; wait={reaped:?}"
        ))),
    }
}
fn stream<C, E>(
    program: &Path,
    directory: &Path,
    worktree: Option<&Path>,
    args: &[&str],
    input: impl Iterator<Item = Oid>,
    checkpoint: &mut C,
    emit: E,
) -> Result<(), Error>
where
    C: FnMut() -> Result<(), Error>,
    E: FnMut(&[u8]) -> Result<(), Error>,
{
    checkpoint()?;
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", "/dev/null")
        .env("XDG_CONFIG_HOME", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_COUNT", "0")
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_GRAFT_FILE", "/dev/null")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ASKPASS", "/usr/bin/false")
        .env("SSH_ASKPASS", "/usr/bin/false")
        .env("LC_ALL", "C")
        .arg("--no-replace-objects")
        .arg("--git-dir")
        .arg(directory);
    if let Some(worktree) = worktree {
        command.arg("--work-tree").arg(worktree);
    }
    for config in CONFIG {
        command.arg("-c").arg(config);
    }
    command
        .args(args)
        .process_group(0)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = command.spawn().map_err(|error| spawn_error(OPERATION, &error))?;
    let result = drive(&mut child, input, checkpoint, emit);
    let cleanup = cleanup(&mut child, signal_history_group);
    match (result, cleanup) {
        (Ok(()), result) => result,
        (Err(error), Ok(())) => Err(error),
        (Err(error), Err(cleanup)) => {
            Err(fault(format!("{error}; process cleanup failed: {cleanup}")))
        }
    }
}
fn drive<C, E>(
    child: &mut Child,
    mut input: impl Iterator<Item = Oid>,
    checkpoint: &mut C,
    mut emit: E,
) -> Result<(), Error>
where
    C: FnMut() -> Result<(), Error>,
    E: FnMut(&[u8]) -> Result<(), Error>,
{
    let mut stdin = Some(child.stdin.take().ok_or_else(|| invalid("history stdin missing"))?);
    let mut stdout = child.stdout.take().ok_or_else(|| invalid("history stdout missing"))?;
    let mut stderr = child.stderr.take().ok_or_else(|| invalid("history stderr missing"))?;
    if let Some(pipe) = &stdin {
        nonblocking(pipe)?;
    }
    nonblocking(&stdout)?;
    nonblocking(&stderr)?;
    let deadline = Instant::now() + BUDGET;
    let mut outgoing = Vec::new();
    let mut written = 0;
    let mut line = Vec::new();
    let mut diagnostics = Diagnostics::default();
    let mut stdout_done = false;
    let mut stderr_done = false;
    loop {
        checkpoint()?;
        if Instant::now() >= deadline {
            return Err(invalid("history metadata process timed out"));
        }
        let mut progressed = false;
        for _ in 0..IO_ROUNDS {
            if written == outgoing.len() && stdin.is_some() {
                match input.next() {
                    Some(id) => {
                        outgoing = format!("{id}\n").into_bytes();
                        written = 0;
                    }
                    None => {
                        stdin = None;
                    }
                }
            }
            let Some(pipe) = &mut stdin else { break };
            match pipe.write(&outgoing[written..]) {
                Ok(0) => return Err(invalid("history stdin closed early")),
                Ok(count) => {
                    written += count;
                    progressed = true;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(fault(error)),
            }
        }
        let mut buffer = [0u8; CHUNK];
        for _ in 0..IO_ROUNDS {
            match stdout.read(&mut buffer) {
                Ok(0) => {
                    stdout_done = true;
                    break;
                }
                Ok(count) => {
                    progressed = true;
                    for byte in &buffer[..count] {
                        if *byte == b'\n' {
                            checkpoint()?;
                            emit(&line)?;
                            line.clear();
                        } else {
                            if line.len() >= MAX_LINE {
                                return Err(invalid("history metadata line limit exceeded"));
                            }
                            line.push(*byte);
                        }
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(fault(error)),
            }
        }
        if !stderr_done {
            let drained = drain_diagnostics(&mut stderr, &mut diagnostics, IO_ROUNDS)?;
            progressed |= drained.progressed;
            stderr_done = drained.closed;
        }
        if let Some(status) = waitid(
            WaitId::Pid(pid(child)?),
            WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT,
        )
        .map_err(fault)?
        {
            if status.exit_status() != Some(0) {
                if !stderr_done {
                    drain_diagnostics(&mut stderr, &mut diagnostics, FINAL_DRAIN_ROUNDS)?;
                }
                return Err(process_failure(
                    status.exit_status(),
                    status.terminating_signal(),
                    &diagnostics,
                ));
            }
            if stdout_done && stderr_done {
                if diagnostics.truncated {
                    return Err(invalid(STDERR_LIMIT_EXCEEDED));
                }
                if stdin.is_some() || !line.is_empty() {
                    return Err(invalid("history metadata stream is truncated"));
                }
                return Ok(());
            }
        }
        if !progressed {
            std::thread::sleep(POLL);
        }
    }
}

struct Drained {
    progressed: bool,
    closed: bool,
}

#[derive(Default)]
struct Diagnostics {
    retained: Vec<u8>,
    truncated: bool,
}

impl Diagnostics {
    fn record(&mut self, bytes: &[u8]) {
        let room = MAX_STDERR.saturating_sub(self.retained.len());
        let kept = bytes.len().min(room);
        self.retained.extend_from_slice(&bytes[..kept]);
        self.truncated |= kept < bytes.len();
    }

    fn render(&self) -> String {
        let text = String::from_utf8_lossy(&self.retained);
        let text = text.trim_end();
        if self.truncated { format!("{text}{STDERR_TRUNCATED}") } else { text.to_owned() }
    }
}

fn drain_diagnostics(
    stderr: &mut impl Read,
    diagnostics: &mut Diagnostics,
    rounds: usize,
) -> Result<Drained, Error> {
    let mut buffer = [0u8; CHUNK];
    let mut progressed = false;
    for _ in 0..rounds {
        match stderr.read(&mut buffer) {
            Ok(0) => return Ok(Drained { progressed, closed: true }),
            Ok(count) => {
                progressed = true;
                diagnostics.record(&buffer[..count]);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(fault(error)),
        }
    }
    Ok(Drained { progressed, closed: false })
}

fn process_failure(
    exit_code: Option<i32>,
    signal: Option<i32>,
    diagnostics: &Diagnostics,
) -> Error {
    let stderr = diagnostics.render();
    match (exit_code, signal) {
        (Some(code), _) => match u8::try_from(code) {
            Ok(exit_code) => crate::command_failure::classify_git_failure(
                &stderr,
                Error::GitExit {
                    operation: OPERATION,
                    exit_code,
                    stdout: String::new(),
                    stderr: stderr.clone(),
                },
            ),
            Err(error) => fault(format!("history metadata exit status {code}: {error}: {stderr}")),
        },
        (None, Some(signal)) => {
            fault(format!("history metadata process terminated by signal {signal}: {stderr}"))
        }
        (None, None) => fault(format!("history metadata process reported no exit: {stderr}")),
    }
}

#[cfg(test)]
#[path = "../tests/unit/history_topology.rs"]
mod tests;
