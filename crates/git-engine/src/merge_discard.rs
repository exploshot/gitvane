use std::fs::{self, File};
use std::io::Write;
use std::path::Path;

use git2::{Repository, RepositoryState};
use shared_errors::Error;
use shared_types::{DiscardOperation, MergeCleanup, MergeOutcome, MergeStatus};

use crate::discard::{capture_external_discard, unix_now};
use crate::git_environment::{GitEnvironmentPolicy, capture_capped_output};
use crate::merge::{
    command, head_oid, output_error, process_error, remove_structural_merge_record,
};
use crate::repository::open_repository;

const OPERATION: &str = "merge_discard";
const BACKUP_ROOT: &str = "gitvane-merge-discard";
const HEAD_FILE: &str = "HEAD";
const MERGE_HEAD_FILE: &str = "MERGE_HEAD";
const MERGE_MESSAGE_FILE: &str = "MERGE_MSG";
const INDEX_FILE: &str = "index";
pub const MERGE_DISCARD_WORKING_PATCH: &str = "working.patch";
const DIFF: &str = "diff";
const RESET: &str = "reset";
const HARD: &str = "--hard";
const HEAD: &str = "HEAD";
const BINARY: &str = "--binary";
const NO_COLOR: &str = "--no-color";
const NO_EXTERNAL_DIFF: &str = "--no-ext-diff";
const NO_TEXT_CONVERSION: &str = "--no-textconv";
const NO_RENAMES: &str = "--no-renames";
const ARGUMENT_TERMINATOR: &str = "--";
const MAX_WORKING_PATCH_BYTES: usize = 64 * 1024 * 1024;
const MAX_COMMAND_DIAGNOSTIC_BYTES: usize = 256 * 1024;
const NOT_IN_MERGE: &str = "repository is not in a merge";
const MERGE_STATE_REMAINS: &str = "merge state remains after discarding the merge";
const BACKUP_PATH_NOT_UTF8: &str = "merge discard backup path is not valid UTF-8";
const FOREIGN_BACKUP_ENTRY: &str = "merge discard backup root holds an entry that is not a backup";
const BACKUP_SEQUENCE_EXHAUSTED: &str = "merge discard backup sequence is exhausted";

pub(crate) fn discard_merge(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<MergeOutcome, Error> {
    let repo = open_repository(repo_path)?;
    if repo.state() != RepositoryState::Merge {
        return Err(Error::Validation { reason: NOT_IN_MERGE.to_owned() });
    }
    let backup = write_backup(&repo, environment)?;
    register_discard_ledger_entry(&repo, &backup, environment)?;
    let mut reset = command(&repo, environment)?;
    reset.arg(RESET).arg(HARD).arg(HEAD);
    let output = capture_capped_output(
        &mut reset,
        OPERATION,
        Some(MAX_COMMAND_DIAGNOSTIC_BYTES),
        MAX_COMMAND_DIAGNOSTIC_BYTES,
    )?;
    if !output.status.success() {
        return Err(output_error(&output));
    }
    remove_structural_merge_record(&repo)?;
    let after = open_repository(repo_path)?;
    if after.state() != RepositoryState::Clean {
        return Err(process_error(MERGE_STATE_REMAINS.to_owned()));
    }
    Ok(MergeOutcome {
        status: MergeStatus::Aborted,
        head_oid: head_oid(&after)?,
        structurally_resolved_paths: Vec::new(),
        cleanup: MergeCleanup::default(),
        discard_backup: Some(backup),
    })
}

// see NGG-4365: makes the merge-abort backup visible in the discard ledger
// (listing, 14-day/500MB retention, cleanup) without duplicating its bytes.
fn register_discard_ledger_entry(
    repo: &Repository,
    backup: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let patch_path = Path::new(backup).join(MERGE_DISCARD_WORKING_PATCH);
    let patch_bytes = fs::read(&patch_path).map_err(io_error)?;
    let affected_paths = affected_paths_from_patch(&patch_bytes);
    capture_external_discard(
        repo,
        DiscardOperation::MergeAbort,
        Path::new(backup),
        affected_paths,
        unix_now()?,
        environment,
    )?;
    Ok(())
}

fn affected_paths_from_patch(bytes: &[u8]) -> Vec<String> {
    let mut paths = std::collections::BTreeSet::new();
    for line in bytes.split(|&byte| byte == b'\n') {
        let Ok(text) = std::str::from_utf8(line) else { continue };
        let Some(rest) = text.strip_prefix("diff --git ") else { continue };
        if let Some((_, tail)) = rest.split_once(" b/") {
            paths.insert(tail.to_owned());
        }
    }
    paths.into_iter().collect()
}

fn write_backup(repo: &Repository, environment: GitEnvironmentPolicy) -> Result<String, Error> {
    let root = repo.commondir().join(BACKUP_ROOT);
    fs::create_dir_all(&root).map_err(io_error)?;
    let directory = root.join(next_sequence(&root)?.to_string());
    let backup = directory
        .to_str()
        .ok_or_else(|| process_error(BACKUP_PATH_NOT_UTF8.to_owned()))?
        .to_owned();
    fs::create_dir(&directory).map_err(io_error)?;
    match populate_backup(repo, &directory, environment) {
        Ok(()) => Ok(backup),
        Err(error) => {
            fs::remove_dir_all(&directory).map_err(|cleanup| {
                process_error(format!("{error}; backup cleanup failed: {cleanup}"))
            })?;
            Err(error)
        }
    }
}

fn next_sequence(root: &Path) -> Result<u64, Error> {
    let mut next = 0_u64;
    for entry in fs::read_dir(root).map_err(io_error)? {
        let name = entry.map_err(io_error)?.file_name();
        let sequence = name
            .to_str()
            .ok_or_else(|| process_error(FOREIGN_BACKUP_ENTRY.to_owned()))?
            .parse::<u64>()
            .map_err(|error| process_error(format!("{FOREIGN_BACKUP_ENTRY}: {error}")))?;
        let following = sequence
            .checked_add(1)
            .ok_or_else(|| process_error(BACKUP_SEQUENCE_EXHAUSTED.to_owned()))?;
        next = next.max(following);
    }
    Ok(next)
}

fn populate_backup(
    repo: &Repository,
    directory: &Path,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let git_directory = repo.path();
    copy_durable(&git_directory.join(MERGE_HEAD_FILE), &directory.join(MERGE_HEAD_FILE))?;
    match fs::copy(git_directory.join(MERGE_MESSAGE_FILE), directory.join(MERGE_MESSAGE_FILE)) {
        Ok(_) => sync_file(&directory.join(MERGE_MESSAGE_FILE))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(io_error(error)),
    }
    copy_durable(&git_directory.join(INDEX_FILE), &directory.join(INDEX_FILE))?;
    write_durable(&directory.join(HEAD_FILE), format!("{}\n", head_oid(repo)?).as_bytes())?;
    let mut diff = command(repo, environment)?;
    diff.args([
        DIFF,
        BINARY,
        NO_COLOR,
        NO_EXTERNAL_DIFF,
        NO_TEXT_CONVERSION,
        NO_RENAMES,
        HEAD,
        ARGUMENT_TERMINATOR,
    ]);
    let output = capture_capped_output(
        &mut diff,
        OPERATION,
        Some(MAX_WORKING_PATCH_BYTES),
        MAX_COMMAND_DIAGNOSTIC_BYTES,
    )?;
    if !output.status.success() {
        return Err(output_error(&output));
    }
    write_durable(&directory.join(MERGE_DISCARD_WORKING_PATCH), &output.stdout)?;
    File::open(directory).and_then(|handle| handle.sync_all()).map_err(io_error)
}

fn copy_durable(source: &Path, target: &Path) -> Result<(), Error> {
    fs::copy(source, target).map_err(io_error)?;
    sync_file(target)
}

fn write_durable(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    let mut file = File::create_new(path).map_err(io_error)?;
    file.write_all(bytes).map_err(io_error)?;
    file.sync_all().map_err(io_error)
}

fn sync_file(path: &Path) -> Result<(), Error> {
    File::open(path).and_then(|handle| handle.sync_all()).map_err(io_error)
}

fn io_error(error: std::io::Error) -> Error {
    process_error(error.to_string())
}
