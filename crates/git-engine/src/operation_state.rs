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
const STASH_REF: &str = "refs/stash";
const AUTOSTASH_MESSAGE_PREFIX: &str = "On ";
const AUTOSTASH_MESSAGE_SUFFIX: &str = ": autostash";
const DETACHED_HEAD_LABEL: &str = "detached HEAD";
const READ_LIMIT_BYTES: u64 = 1024 * 1024;
const COMMENT_BYTE: u8 = b'#';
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
    update.set_target(ref_name, oid, None, &format!("{ref_name}: updated by GitVane"))?;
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
            heads.push(Oid::from_str(line).map_err(|error| git_err(READ_OPERATION, error))?);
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

fn current_branch_label(repo: &Repository) -> Result<String, Error> {
    match repo.head() {
        Ok(head) => {
            head.shorthand().map(ToOwned::to_owned).map_err(|error| git_err(OPERATION, error))
        }
        Err(error) if error.code() == ErrorCode::UnbornBranch => Ok(DETACHED_HEAD_LABEL.to_owned()),
        Err(error) => Err(git_err(OPERATION, error)),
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
    let oid = Oid::from_str(text.trim()).map_err(|error| git_err(OPERATION, error))?;
    let signature = repo.signature().map_err(|error| git_err(OPERATION, error))?;
    let branch = current_branch_label(repo)?;
    let message = format!("{AUTOSTASH_MESSAGE_PREFIX}{branch}{AUTOSTASH_MESSAGE_SUFFIX}");
    let mut update = transaction(repo, policy, OPERATION)?;
    update.lock_ref(STASH_REF)?;
    update.set_target(STASH_REF, oid, Some(&signature), &message)?;
    update.finish()?;
    remove_optional(&path)
}

fn sequencer_exhausted(todo: &[u8]) -> bool {
    for line in todo.split(|byte| *byte == b'\n') {
        let trimmed = line.trim_ascii();
        if !trimmed.is_empty() && trimmed.first() != Some(&COMMENT_BYTE) {
            return false;
        }
    }
    true
}

pub(crate) fn remove_branch_state(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
) -> Result<(), Error> {
    restore_autostash(repo, policy)?;
    for file in [MERGE_HEAD_FILE, MERGE_MODE_FILE, MERGE_MSG_FILE, MERGE_RR_FILE, SQUASH_MSG_FILE] {
        remove_optional(&state_path(repo, file))?;
    }
    for name in [WorktreeRef::AutoMerge, WorktreeRef::CherryPickHead, WorktreeRef::RevertHead] {
        remove_worktree_ref(repo, policy, name)?;
    }
    if let Some(files) = SequencerFiles::read(repo)?
        && sequencer_exhausted(&files.todo)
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

fn parse_oid_file(bytes: &[u8], path: &Path) -> Result<Oid, Error> {
    let text = std::str::from_utf8(bytes).map_err(|error| Error::Repo {
        operation: READ_OPERATION,
        path: Some(path.to_path_buf()),
        detail: error.to_string(),
    })?;
    Oid::from_str(text.trim()).map_err(|error| git_err(READ_OPERATION, error))
}

impl SequencerFiles {
    pub(crate) fn read(repo: &Repository) -> Result<Option<Self>, Error> {
        let directory = sequencer_directory(repo);
        let head_path = directory.join(SEQUENCER_HEAD_FILE);
        let head_bytes = match read_optional(&head_path)? {
            Some(bytes) => bytes,
            None => return Ok(None),
        };
        let head = parse_oid_file(&head_bytes, &head_path)?;
        let abort_safety_path = directory.join(SEQUENCER_ABORT_SAFETY_FILE);
        let abort_safety = match read_optional(&abort_safety_path)? {
            Some(bytes) if !bytes.trim_ascii().is_empty() => {
                Some(parse_oid_file(&bytes, &abort_safety_path)?)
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
                detail: "state file exceeds the 1 MiB read cap".to_owned(),
            });
        }
        read_optional(&path)
    }

    pub(crate) fn write(&self, file: &str, bytes: &[u8]) -> Result<(), Error> {
        publish(&self.root.join(file), bytes)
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
