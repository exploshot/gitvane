use std::ffi::CStr;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use git2::{ErrorCode, Oid, Repository};
use shared_errors::Error;

use crate::GitEnvironmentPolicy;
use crate::atomic_write;
use crate::ref_transaction::transaction;
use crate::repository::git_err;

const OPERATION: &str = "operation_state";
const READ_OPERATION: &str = "read_operation_state";
const MERGE_HEAD_FILE: &str = "MERGE_HEAD";
const MERGE_MODE_FILE: &str = "MERGE_MODE";
const MERGE_MSG_FILE: &str = "MERGE_MSG";
const MERGE_RR_FILE: &str = "MERGE_RR";
const SQUASH_MSG_FILE: &str = "SQUASH_MSG";
const MERGE_AUTOSTASH_FILE: &str = "MERGE_AUTOSTASH";
const NO_FF_MODE: &str = "no-ff";
const SEQUENCER_DIRECTORY: &str = "sequencer";
const SEQUENCER_HEAD_FILE: &str = "head";
const SEQUENCER_TODO_FILE: &str = "todo";
const SEQUENCER_ABORT_SAFETY_FILE: &str = "abort-safety";
const SEQUENCER_OPTS_FILE: &str = "opts";
pub(crate) const STASH_REF: &str = "refs/stash";
const AUTOSTASH_MESSAGE: &str = "autostash";
const READ_LIMIT_BYTES: u64 = 64 * 1024 * 1024;
const SINGLE_QUOTE: u8 = b'\'';
const BANG: u8 = b'!';
const BACKSLASH: u8 = b'\\';

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum WorktreeRef {
    OrigHead,
    CherryPickHead,
    RevertHead,
    RebaseHead,
    AutoMerge,
}

impl WorktreeRef {
    fn name(self) -> &'static str {
        match self {
            Self::OrigHead => "ORIG_HEAD",
            Self::CherryPickHead => "CHERRY_PICK_HEAD",
            Self::RevertHead => "REVERT_HEAD",
            Self::RebaseHead => "REBASE_HEAD",
            Self::AutoMerge => "AUTO_MERGE",
        }
    }
}

fn state_path(repo: &Repository, file: &str) -> PathBuf {
    repo.path().join(file)
}

fn io_error(operation: &'static str, path: &Path, error: std::io::Error) -> Error {
    Error::Repo { operation, path: Some(path.to_path_buf()), detail: error.to_string() }
}

fn read_optional(path: &Path) -> Result<Option<Vec<u8>>, Error> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(io_error(READ_OPERATION, path, error)),
    }
}

fn remove_optional(path: &Path) -> Result<(), Error> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error(OPERATION, path, error)),
    }
}

fn publish(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    atomic_write::publish(path, bytes, false).map_err(|error| io_error(OPERATION, path, error))
}

pub(crate) fn write_worktree_ref(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    name: WorktreeRef,
    oid: Oid,
) -> Result<(), Error> {
    let ref_name = name.name();
    let mut update = transaction(repo, policy, OPERATION)?;
    update.lock_ref(ref_name)?;
    update.set_target(ref_name, oid, None, format!("{ref_name}: updated by GitVane"))?;
    update.finish()
}

pub(crate) fn remove_worktree_ref(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    name: WorktreeRef,
) -> Result<(), Error> {
    let ref_name = name.name();
    match repo.find_reference(ref_name) {
        Ok(_) => {
            let mut update = transaction(repo, policy, OPERATION)?;
            update.lock_ref(ref_name)?;
            update.remove(ref_name)?;
            update.finish()
        }
        Err(error) if error.code() == ErrorCode::NotFound => Ok(()),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

pub(crate) fn worktree_ref_target(
    repo: &Repository,
    name: WorktreeRef,
) -> Result<Option<Oid>, Error> {
    match repo.find_reference(name.name()) {
        Ok(reference) => Ok(reference.target()),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

pub(crate) struct MergeState {
    pub(crate) heads: Vec<Oid>,
    pub(crate) mode: Option<&'static str>,
    pub(crate) message: Vec<u8>,
}

impl MergeState {
    pub(crate) fn write(&self, repo: &Repository) -> Result<(), Error> {
        let mut heads = String::new();
        for head in &self.heads {
            heads.push_str(&head.to_string());
            heads.push('\n');
        }
        publish(&state_path(repo, MERGE_HEAD_FILE), heads.as_bytes())?;
        if let Some(mode) = self.mode {
            publish(&state_path(repo, MERGE_MODE_FILE), mode.as_bytes())?;
        } else {
            publish(&state_path(repo, MERGE_MODE_FILE), b"")?;
        }
        publish(&state_path(repo, MERGE_MSG_FILE), &self.message)?;
        Ok(())
    }

    pub(crate) fn read(repo: &Repository) -> Result<Option<Self>, Error> {
        let heads_bytes = match read_optional(&state_path(repo, MERGE_HEAD_FILE))? {
            Some(bytes) => bytes,
            None => return Ok(None),
        };
        let heads_text = String::from_utf8(heads_bytes).map_err(|error| Error::Repo {
            operation: READ_OPERATION,
            path: Some(state_path(repo, MERGE_HEAD_FILE)),
            detail: error.to_string(),
        })?;
        let mut heads = Vec::new();
        for line in heads_text.lines().filter(|line| !line.is_empty()) {
            heads.push(
                crate::validation::parse_repository_oid(repo, line)
                    .map_err(|error| git_err(READ_OPERATION, error))?,
            );
        }
        let mode = match read_optional(&state_path(repo, MERGE_MODE_FILE))? {
            Some(bytes) if bytes.trim_ascii() == NO_FF_MODE.as_bytes() => Some(NO_FF_MODE),
            _ => None,
        };
        let mut state = Self { heads, mode, message: Vec::new() };
        if let Some(message) = read_optional(&state_path(repo, MERGE_MSG_FILE))? {
            state.message.extend(message);
        }
        Ok(Some(state))
    }
}

fn restore_autostash(repo: &Repository, policy: GitEnvironmentPolicy) -> Result<(), Error> {
    let path = state_path(repo, MERGE_AUTOSTASH_FILE);
    let bytes = match read_optional(&path)? {
        Some(bytes) => bytes,
        None => return Ok(()),
    };
    let text = String::from_utf8(bytes).map_err(|error| Error::Repo {
        operation: OPERATION,
        path: Some(path.clone()),
        detail: error.to_string(),
    })?;
    let oid = crate::validation::parse_repository_oid(repo, text.trim())
        .map_err(|error| git_err(OPERATION, error))?;
    let signature = reflog_identity(repo, policy)?;
    let mut update = transaction(repo, policy, OPERATION)?;
    update.lock_ref(STASH_REF)?;
    // A ref created fresh (no prior stash) gets no reflog from set_target
    // alone (libgit2 refdb_fs.c); build it explicitly so `git stash list`
    // still finds the entry. See NGG-4248.
    let mut log = repo.reflog(STASH_REF).map_err(|error| git_err(OPERATION, error))?;
    log.append(oid, &signature, Some(AUTOSTASH_MESSAGE))
        .map_err(|error| git_err(OPERATION, error))?;
    update.set_target(STASH_REF, oid, Some(&signature), AUTOSTASH_MESSAGE)?;
    update.set_reflog(STASH_REF, log)?;
    update.finish()?;
    remove_optional(&path)
}

fn on_last_step(todo: &[u8]) -> bool {
    todo.iter().position(|byte| *byte == b'\n').is_none_or(|end| end + 1 == todo.len())
}

pub(crate) fn has_merge_autostash(repo: &Repository) -> Result<bool, Error> {
    let path = state_path(repo, MERGE_AUTOSTASH_FILE);
    path.try_exists().map_err(|error| io_error(READ_OPERATION, &path, error))
}

pub(crate) fn remove_branch_state(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
) -> Result<(), Error> {
    restore_autostash(repo, policy)?;
    clear_branch_state(repo, policy, true)
}

pub(crate) fn clear_branch_state(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    clear_auto_merge: bool,
) -> Result<(), Error> {
    let mut stepping = false;
    for name in [WorktreeRef::CherryPickHead, WorktreeRef::RevertHead] {
        stepping |= worktree_ref_target(repo, name)?.is_some();
    }
    for file in [MERGE_HEAD_FILE, MERGE_MODE_FILE, MERGE_MSG_FILE, MERGE_RR_FILE, SQUASH_MSG_FILE] {
        remove_optional(&state_path(repo, file))?;
    }
    let mut cleared = vec![WorktreeRef::CherryPickHead, WorktreeRef::RevertHead];
    if clear_auto_merge {
        cleared.push(WorktreeRef::AutoMerge);
    }
    for name in cleared {
        remove_worktree_ref(repo, policy, name)?;
    }
    if stepping
        && let Some(files) = SequencerFiles::read(repo)?
        && on_last_step(&files.todo)
    {
        SequencerFiles::remove(repo)?;
    }
    Ok(())
}

pub(crate) struct SequencerFiles {
    pub(crate) head: Oid,
    pub(crate) abort_safety: Option<Oid>,
    pub(crate) todo: Vec<u8>,
    pub(crate) options: Vec<u8>,
}

fn sequencer_directory(repo: &Repository) -> PathBuf {
    repo.path().join(SEQUENCER_DIRECTORY)
}

fn parse_oid_file(repo: &Repository, bytes: &[u8], path: &Path) -> Result<Oid, Error> {
    let text = std::str::from_utf8(bytes).map_err(|error| Error::Repo {
        operation: READ_OPERATION,
        path: Some(path.to_path_buf()),
        detail: error.to_string(),
    })?;
    crate::validation::parse_repository_oid(repo, text.trim())
        .map_err(|error| git_err(READ_OPERATION, error))
}

impl SequencerFiles {
    pub(crate) fn read(repo: &Repository) -> Result<Option<Self>, Error> {
        let directory = sequencer_directory(repo);
        let head_path = directory.join(SEQUENCER_HEAD_FILE);
        let head_bytes = match read_optional(&head_path)? {
            Some(bytes) => bytes,
            None => return Ok(None),
        };
        let head = parse_oid_file(repo, &head_bytes, &head_path)?;
        let abort_safety_path = directory.join(SEQUENCER_ABORT_SAFETY_FILE);
        let abort_safety = match read_optional(&abort_safety_path)? {
            Some(bytes) if !bytes.trim_ascii().is_empty() => {
                Some(parse_oid_file(repo, &bytes, &abort_safety_path)?)
            }
            _ => None,
        };
        let mut files = Self { head, abort_safety, todo: Vec::new(), options: Vec::new() };
        if let Some(todo) = read_optional(&directory.join(SEQUENCER_TODO_FILE))? {
            files.todo.extend(todo);
        }
        if let Some(options) = read_optional(&directory.join(SEQUENCER_OPTS_FILE))? {
            files.options.extend(options);
        }
        Ok(Some(files))
    }

    pub(crate) fn write(&self, repo: &Repository) -> Result<(), Error> {
        let directory = sequencer_directory(repo);
        std::fs::create_dir_all(&directory)
            .map_err(|error| io_error(OPERATION, &directory, error))?;
        publish(&directory.join(SEQUENCER_HEAD_FILE), format!("{}\n", self.head).as_bytes())?;
        if let Some(abort_safety) = self.abort_safety {
            publish(
                &directory.join(SEQUENCER_ABORT_SAFETY_FILE),
                format!("{abort_safety}\n").as_bytes(),
            )?;
        } else {
            publish(&directory.join(SEQUENCER_ABORT_SAFETY_FILE), b"")?;
        }
        publish(&directory.join(SEQUENCER_TODO_FILE), &self.todo)?;
        publish(&directory.join(SEQUENCER_OPTS_FILE), &self.options)?;
        Ok(())
    }

    pub(crate) fn remove(repo: &Repository) -> Result<(), Error> {
        let directory = sequencer_directory(repo);
        match std::fs::remove_dir_all(&directory) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io_error(OPERATION, &directory, error)),
        }
    }
}

pub(crate) struct StateDirectory {
    root: PathBuf,
}

impl StateDirectory {
    pub(crate) fn open(repo: &Repository, name: &str) -> Self {
        Self { root: repo.path().join(name) }
    }

    pub(crate) fn exists(&self) -> bool {
        self.root.is_dir()
    }

    pub(crate) fn create(&self) -> Result<(), Error> {
        std::fs::create_dir_all(&self.root).map_err(|error| io_error(OPERATION, &self.root, error))
    }

    pub(crate) fn read(&self, file: &str) -> Result<Option<Vec<u8>>, Error> {
        let path = self.root.join(file);
        let metadata = match std::fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(io_error(READ_OPERATION, &path, error)),
        };
        if metadata.len() > READ_LIMIT_BYTES {
            return Err(Error::Repo {
                operation: READ_OPERATION,
                path: Some(path),
                detail: "state file exceeds the 64 MiB read cap".to_owned(),
            });
        }
        read_optional(&path)
    }

    pub(crate) fn write(&self, file: &str, bytes: &[u8]) -> Result<(), Error> {
        publish(&self.root.join(file), bytes)
    }

    pub(crate) fn append(&self, file: &str, bytes: &[u8]) -> Result<(), Error> {
        let path = self.root.join(file);
        let mut handle = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .map_err(|error| io_error(OPERATION, &path, error))?;
        std::io::Write::write_all(&mut handle, bytes)
            .map_err(|error| io_error(OPERATION, &path, error))?;
        atomic_write::sync_file(&handle).map_err(|error| io_error(OPERATION, &path, error))
    }

    pub(crate) fn remove_file(&self, file: &str) -> Result<(), Error> {
        remove_optional(&self.root.join(file))
    }

    pub(crate) fn remove_all(&self) -> Result<(), Error> {
        match std::fs::remove_dir_all(&self.root) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io_error(OPERATION, &self.root, error)),
        }
    }
}

pub(crate) fn quote_shell(value: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(value.len() + 2);
    result.push(SINGLE_QUOTE);
    for &byte in value {
        if byte == SINGLE_QUOTE || byte == BANG {
            result.push(SINGLE_QUOTE);
            result.push(BACKSLASH);
            result.push(byte);
            result.push(SINGLE_QUOTE);
        } else {
            result.push(byte);
        }
    }
    result.push(SINGLE_QUOTE);
    result
}

pub(crate) fn unquote_shell(text: &str) -> Option<Vec<String>> {
    let mut characters = text.chars().peekable();
    let mut tokens = Vec::new();
    loop {
        while matches!(characters.peek(), Some(next) if next.is_whitespace()) {
            characters.next();
        }
        if characters.peek().is_none() {
            break;
        }
        if characters.next() != Some('\'') {
            return None;
        }
        let mut token = String::new();
        loop {
            match characters.next() {
                None => return None,
                Some('\'') => {
                    let mut lookahead = characters.clone();
                    let escaped = match (lookahead.next(), lookahead.next(), lookahead.next()) {
                        (Some('\\'), Some(escaped @ ('\'' | '!')), Some('\'')) => Some(escaped),
                        _ => None,
                    };
                    let Some(escaped) = escaped else { break };
                    characters.next();
                    characters.next();
                    characters.next();
                    token.push(escaped);
                }
                Some(other) => token.push(other),
            }
        }
        tokens.push(token);
    }
    Some(tokens)
}

const FALLBACK_REFLOG_NAME: &str = "gitvane";
const UNRESOLVED_DOMAIN_SUFFIX: &str = ".(none)";
const FALLBACK_HOSTNAME: &str = "localhost";
const INITIAL_PASSWD_BUFFER_BYTES: usize = 16384;
const MAX_PASSWD_BUFFER_BYTES: usize = 1024 * 1024;

enum PasswdLookup {
    Found(String, String),
    TooSmall,
    Absent,
}

fn passwd_entry(uid: libc::uid_t, buffer: &mut [u8]) -> PasswdLookup {
    let mut passwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    let status = unsafe {
        libc::getpwuid_r(
            uid,
            &mut passwd,
            buffer.as_mut_ptr().cast::<libc::c_char>(),
            buffer.len(),
            &mut result,
        )
    };
    if status == libc::ERANGE {
        return PasswdLookup::TooSmall;
    }
    if status != 0 || result.is_null() || passwd.pw_name.is_null() {
        return PasswdLookup::Absent;
    }
    let login = unsafe { CStr::from_ptr(passwd.pw_name) }.to_string_lossy().into_owned();
    let real_name = if passwd.pw_gecos.is_null() {
        login.clone()
    } else {
        let gecos = unsafe { CStr::from_ptr(passwd.pw_gecos) }.to_string_lossy().into_owned();
        match gecos.split(',').next() {
            Some(value) if !value.is_empty() => value.to_owned(),
            _ => login.clone(),
        }
    };
    PasswdLookup::Found(real_name, login)
}

fn passwd_identity() -> Option<(String, String)> {
    let uid = unsafe { libc::geteuid() };
    let mut buffer_len = INITIAL_PASSWD_BUFFER_BYTES;
    loop {
        let mut buffer = vec![0u8; buffer_len];
        match passwd_entry(uid, &mut buffer) {
            PasswdLookup::Found(real_name, login) => return Some((real_name, login)),
            PasswdLookup::TooSmall if buffer_len < MAX_PASSWD_BUFFER_BYTES => buffer_len *= 2,
            PasswdLookup::TooSmall | PasswdLookup::Absent => return None,
        }
    }
}

fn system_hostname() -> Option<String> {
    let mut buffer = vec![0u8; 256];
    let status =
        unsafe { libc::gethostname(buffer.as_mut_ptr().cast::<libc::c_char>(), buffer.len()) };
    if status != 0 {
        return None;
    }
    let end = match buffer.iter().position(|byte| *byte == 0) {
        Some(index) => index,
        None => buffer.len(),
    };
    let hostname = String::from_utf8_lossy(&buffer[..end]).into_owned();
    if hostname.is_empty() { None } else { Some(hostname) }
}

// see NGG-4248: no getaddrinfo FQDN enrichment, unlike git's ident.c
fn default_identity() -> (String, String) {
    let (name, login) = match passwd_identity() {
        Some(identity) => identity,
        None => (FALLBACK_REFLOG_NAME.to_owned(), FALLBACK_REFLOG_NAME.to_owned()),
    };
    let host = match system_hostname() {
        Some(host) => host,
        None => FALLBACK_HOSTNAME.to_owned(),
    };
    let domain =
        if host.contains('.') { host } else { format!("{host}{UNRESOLVED_DOMAIN_SUFFIX}") };
    (name, format!("{login}@{domain}"))
}

pub(crate) fn reflog_identity(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
) -> Result<git2::Signature<'static>, Error> {
    match crate::caller_config::signature(repo, policy, false) {
        Ok(signature) => Ok(signature),
        Err(error) if error.code() == ErrorCode::NotFound => {
            let (name, email) = default_identity();
            git2::Signature::now(&name, &email).map_err(|error| git_err(OPERATION, error))
        }
        Err(error) => Err(git_err(OPERATION, error)),
    }
}
