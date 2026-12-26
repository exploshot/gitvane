use git2::{ErrorCode, Repository, RepositoryState};
use serde::Deserialize;
use shared_errors::{CommitCause, Error};
use shared_types::{CommitIdentity, CommitOutcome, CommitRequest, Signature};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::command_failure::{MAX_ERROR_CHARS, bounded_failure_detail, printable};
use crate::git_environment::{
    GitEnvironmentPolicy, output_within_limit, select_repository_location, worktree_git_command,
};
use crate::repository::{git_err, open_repository};

const EMPTY_MESSAGE: &str = "commit message must not be empty or contain NUL";
const INVALID_SIGNATURE: &str = "commit signature is malformed";
const ACTIVE_MAILBOX: &str =
    "`git am` is in progress; finish it with `git am --continue` or `git am --abort`";
const ACTIVE_OPERATION: &str = "repository has an active operation or unresolved conflicts";
pub const EMPTY_INDEX: &str = "index has no changes relative to HEAD";
const UNBORN_AMEND: &str = "cannot amend an unborn HEAD";
const MAX_OFFSET_MINUTES: i32 = 23 * 60 + 59;
const DIRECTORY_FLAG: &str = "-C";
const COMMIT: &str = "commit";
const QUIET: &str = "--quiet";
const AMEND: &str = "--amend";
const NO_VERIFY: &str = "--no-verify";
const MESSAGE_FLAG: &str = "-m";
const TRACE_EVENT_ENV: &str = "GIT_TRACE2_EVENT";
const TRACE_PARENT_NAME_ENV: &str = "GIT_TRACE2_PARENT_NAME";
const TRACE_PARENT_SID_ENV: &str = "GIT_TRACE2_PARENT_SID";
const CHILD_START_EVENT: &str = "child_start";
const CHILD_EXIT_EVENT: &str = "child_exit";
const HOOK_CHILD_CLASS: &str = "hook";
const CMD_NAME_EVENT: &str = "cmd_name";
const COMMIT_HIERARCHY: &str = "commit";
const MAX_TRACE_LINE_BYTES: u64 = 1 << 16;
const MAX_HOOK_NAME_BYTES: usize = 64;
const HOOK_STATUS_LABEL: &str = "hook exited with status";
const ATTRIBUTION_UNAVAILABLE_LABEL: &str = "hook attribution unavailable";
const INVALID_HOOK_NAME: &str = "trace names an invalid hook";
const AUTHOR_NAME_ENV: &str = "GIT_AUTHOR_NAME";
const AUTHOR_EMAIL_ENV: &str = "GIT_AUTHOR_EMAIL";
const AUTHOR_DATE_ENV: &str = "GIT_AUTHOR_DATE";
const COMMITTER_DATE_ENV: &str = "GIT_COMMITTER_DATE";
const COMMITTER_NAME_ENV: &str = "GIT_COMMITTER_NAME";
const COMMITTER_EMAIL_ENV: &str = "GIT_COMMITTER_EMAIL";
const WORKDIR_REQUIRED: &str = "commit requires a repository worktree";
const COMMIT_FAILED: &str = "git commit failed without diagnostic output";
const MINUTES_PER_HOUR: i32 = 60;
const LOCAL_AUTHOR_TIME: &str = "local author time is unavailable";
const SECONDS_PER_MINUTE: i64 = 60;

pub fn current_author_signature(name: String, email: String) -> Result<Signature, Error> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| commit_error(LOCAL_AUTHOR_TIME))?;
    let timestamp =
        i64::try_from(elapsed.as_secs()).map_err(|_| commit_error(LOCAL_AUTHOR_TIME))?;
    author_signature_at(name, email, timestamp)
}

pub fn author_signature_at(
    name: String,
    email: String,
    timestamp: i64,
) -> Result<Signature, Error> {
    let mut local = std::mem::MaybeUninit::<libc::tm>::uninit();
    let result = unsafe { libc::localtime_r(&timestamp, local.as_mut_ptr()) };
    if result.is_null() {
        return Err(commit_error(LOCAL_AUTHOR_TIME));
    }
    let local = unsafe { local.assume_init() };
    let offset_minutes = i32::try_from(local.tm_gmtoff / SECONDS_PER_MINUTE)
        .map_err(|_| commit_error(LOCAL_AUTHOR_TIME))?;
    let signature = Signature { name, email, timestamp, offset_minutes };
    validated_signature(&signature)?;
    Ok(signature)
}

pub fn get_commit_identity(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<Option<CommitIdentity>, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let author = crate::caller_config::signature(&repo, environment, true);
    let author = match author {
        Ok(author) => author,
        Err(error) if error.code() == ErrorCode::NotFound => {
            return Ok(None);
        }
        Err(error) => return Err(git_err("resolve_commit_identity", error)),
    };
    let name = author.name().map_err(|error| git_err("resolve_commit_identity", error))?.to_owned();
    let email =
        author.email().map_err(|error| git_err("resolve_commit_identity", error))?.to_owned();
    validated_signature(&Signature {
        name: name.clone(),
        email: email.clone(),
        timestamp: author.when().seconds(),
        offset_minutes: author.when().offset_minutes(),
    })?;
    Ok(Some(CommitIdentity { name, email }))
}

pub fn create_commit(
    repo_path: &str,
    request: &CommitRequest,
    environment: GitEnvironmentPolicy,
) -> Result<CommitOutcome, Error> {
    write_commit(repo_path, request, false, environment)
}

pub fn amend_commit(
    repo_path: &str,
    request: &CommitRequest,
    environment: GitEnvironmentPolicy,
) -> Result<CommitOutcome, Error> {
    write_commit(repo_path, request, true, environment)
}

pub(crate) fn is_intent_to_add(entry: &git2::IndexEntry) -> bool {
    entry.flags_extended & git2::IndexEntryExtendedFlag::INTENT_TO_ADD.bits() != 0
}

pub(crate) fn staged_tree(
    repo: &Repository,
    map_git_error: impl Fn(git2::Error) -> Error,
) -> Result<git2::Tree<'_>, Error> {
    let index = repo.index().map_err(&map_git_error)?;
    let mut committed = git2::Index::new().map_err(&map_git_error)?;
    index
        .iter()
        .filter(|entry| !is_intent_to_add(entry))
        .try_for_each(|entry| committed.add(&entry).map_err(&map_git_error))?;
    let tree_oid = committed.write_tree_to(repo).map_err(&map_git_error)?;
    repo.find_tree(tree_oid).map_err(map_git_error)
}

fn write_commit(
    repo_path: &str,
    request: &CommitRequest,
    amend: bool,
    environment: GitEnvironmentPolicy,
) -> Result<CommitOutcome, Error> {
    if request.message.trim().is_empty() || request.message.contains('\0') {
        return Err(commit_error(EMPTY_MESSAGE));
    }
    validated_signature(&request.author)?;
    let repo = crate::caller_config::open(repo_path, environment)?;
    let index = repo.index().map_err(|err| git_err("repo_index", err))?;
    if repo.state() == RepositoryState::ApplyMailbox {
        return Err(commit_error(ACTIVE_MAILBOX));
    }
    if !matches!(repo.state(), RepositoryState::Clean | RepositoryState::Bisect)
        || index.has_conflicts()
    {
        return Err(commit_error(ACTIVE_OPERATION));
    }
    let head = head_commit(&repo)?;
    if amend && head.is_none() {
        return Err(commit_error(UNBORN_AMEND));
    }
    let tree = staged_tree(&repo, |err| git_err("staged_tree", err))?;
    let unchanged = head.as_ref().map_or(tree.is_empty(), |head| head.tree_id() == tree.id());
    if unchanged && !amend {
        return Err(Error::Validation { reason: EMPTY_INDEX.to_owned() });
    }
    let workdir = repo.workdir().ok_or_else(|| commit_error(WORKDIR_REQUIRED))?;
    let date = git_date(&request.author);
    let mut command = worktree_git_command();
    command.arg(DIRECTORY_FLAG).arg(workdir).arg(COMMIT).arg(QUIET);
    select_repository_location(&mut command, &repo, environment)?;
    command.stdin(Stdio::null());
    match request.committer_date.as_deref() {
        Some(committer_date) => {
            command.env(COMMITTER_DATE_ENV, committer_date);
        }
        None => remove_inherited(&mut command, COMMITTER_DATE_ENV, environment),
    }
    match request.author_date.as_deref() {
        Some(author_date) => {
            command.env(AUTHOR_DATE_ENV, author_date);
        }
        None if amend => remove_inherited(&mut command, AUTHOR_DATE_ENV, environment),
        None => {
            command.env(AUTHOR_DATE_ENV, &date);
        }
    }
    if amend {
        command.arg(AMEND);
    } else {
        command
            .env(AUTHOR_NAME_ENV, &request.author.name)
            .env(AUTHOR_EMAIL_ENV, &request.author.email);
    }
    match crate::caller_config::signature(&repo, environment, false) {
        Ok(_) => {}
        Err(error) if error.code() == ErrorCode::NotFound => {
            command
                .env(COMMITTER_NAME_ENV, &request.author.name)
                .env(COMMITTER_EMAIL_ENV, &request.author.email);
        }
        Err(error) => return Err(git_err("resolve_commit_identity", error)),
    }
    if request.no_verify {
        command.arg(NO_VERIFY);
    }
    let trace = tempfile::NamedTempFile::new().map_err(|error| commit_error(&error.to_string()))?;
    command.env(TRACE_EVENT_ENV, trace.path());
    command.env_remove(TRACE_PARENT_NAME_ENV).env_remove(TRACE_PARENT_SID_ENV);
    command.arg(MESSAGE_FLAG).arg(&request.message);
    let output = output_within_limit(&mut command, COMMIT)?;
    if !output.status.success() {
        let (prefix, suffix, hook_rejected) = match attribute_hook(trace.path()) {
            Ok(HookAttribution::Hook { name, code }) => {
                (format!("{name} {HOOK_STATUS_LABEL} {code}: "), String::new(), true)
            }
            Ok(HookAttribution::Unattributed) => (String::new(), String::new(), false),
            Err(reason) => {
                (String::new(), format!(" ({ATTRIBUTION_UNAVAILABLE_LABEL}: {reason})"), false)
            }
        };
        let budget =
            MAX_ERROR_CHARS.saturating_sub(prefix.chars().count() + suffix.chars().count());
        let detail = printable(&bounded_failure_detail(&output.stdout, &output.stderr, budget));
        let detail = if detail.is_empty() { COMMIT_FAILED.to_owned() } else { detail };
        let message = format!("{prefix}{detail}{suffix}");
        return Err(if hook_rejected {
            hook_rejection_error(&message)
        } else {
            commit_error(&message)
        });
    }
    let head = repo.head().map_err(|error| git_err("repo_head", error))?;
    let commit = head.peel_to_commit().map_err(|error| git_err("head_commit", error))?;
    Ok(CommitOutcome {
        commit_oid: commit.id().to_string(),
        stdout: Some(String::from_utf8_lossy(&output.stdout).into_owned()),
        stderr: Some(String::from_utf8_lossy(&output.stderr).into_owned()),
    })
}

#[derive(Deserialize)]
struct TraceEvent {
    sid: String,
    event: String,
    hierarchy: Option<String>,
    child_id: Option<u64>,
    child_class: Option<String>,
    hook_name: Option<String>,
    code: Option<i32>,
}

enum HookAttribution {
    Hook { name: String, code: i32 },
    Unattributed,
}

fn valid_hook_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_HOOK_NAME_BYTES
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

fn attribute_hook(trace: &Path) -> Result<HookAttribution, Error> {
    let mut reader =
        BufReader::new(File::open(trace).map_err(|error| commit_error(&error.to_string()))?);
    let mut line = Vec::new();
    let mut top_sid = None;
    let mut hooks = HashMap::new();
    let mut last_failure = HookAttribution::Unattributed;
    loop {
        line.clear();
        let read = (&mut reader)
            .take(MAX_TRACE_LINE_BYTES)
            .read_until(b'\n', &mut line)
            .map_err(|error| commit_error(&error.to_string()))?;
        if read == 0 {
            return Ok(last_failure);
        }
        let event: TraceEvent =
            serde_json::from_slice(&line).map_err(|error| commit_error(&error.to_string()))?;
        if event.event == CMD_NAME_EVENT && event.hierarchy.as_deref() == Some(COMMIT_HIERARCHY) {
            top_sid = Some(event.sid);
            continue;
        }
        if top_sid.as_deref() != Some(event.sid.as_str()) {
            continue;
        }
        match (event.event.as_str(), event.child_id, event.code) {
            (CHILD_START_EVENT, Some(id), _)
                if event.child_class.as_deref() == Some(HOOK_CHILD_CLASS) =>
            {
                let name = event.hook_name.filter(|name| valid_hook_name(name));
                hooks.insert(id, name.ok_or_else(|| commit_error(INVALID_HOOK_NAME))?);
            }
            (CHILD_EXIT_EVENT, Some(id), Some(code)) if code != 0 => {
                last_failure = match hooks.get(&id) {
                    Some(name) => HookAttribution::Hook { name: name.clone(), code },
                    None => HookAttribution::Unattributed,
                };
            }
            _ => {}
        }
    }
}

fn remove_inherited(command: &mut Command, name: &str, environment: GitEnvironmentPolicy) {
    match environment {
        GitEnvironmentPolicy::ScrubInherited => {
            command.env_remove(name);
        }
        GitEnvironmentPolicy::HonourCaller => {}
    }
}

fn git_date(signature: &Signature) -> String {
    let offset = signature.offset_minutes.abs();
    let sign = if signature.offset_minutes < 0 { '-' } else { '+' };
    format!(
        "@{} {sign}{:02}{:02}",
        signature.timestamp,
        offset / MINUTES_PER_HOUR,
        offset % MINUTES_PER_HOUR
    )
}

pub(crate) fn head_commit(repo: &Repository) -> Result<Option<git2::Commit<'_>>, Error> {
    match repo.head() {
        Ok(head) => head.peel_to_commit().map(Some).map_err(|err| git_err("head_commit", err)),
        Err(err) if err.code() == ErrorCode::UnbornBranch => Ok(None),
        Err(err) => Err(git_err("repo_head", err)),
    }
}

pub(crate) fn signature_fields_are_valid(signature: &Signature) -> bool {
    !signature.name.trim().is_empty()
        && !signature.email.trim().is_empty()
        && signature.name.trim() == signature.name
        && signature.email.trim() == signature.email
        && !signature.name.chars().any(|ch| ch.is_control() || matches!(ch, '<' | '>'))
        && !signature
            .email
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control() || matches!(ch, '<' | '>'))
        && (-MAX_OFFSET_MINUTES..=MAX_OFFSET_MINUTES).contains(&signature.offset_minutes)
}

pub(crate) fn build_signature(
    signature: &Signature,
) -> Result<git2::Signature<'static>, git2::Error> {
    git2::Signature::new(
        &signature.name,
        &signature.email,
        &git2::Time::new(signature.timestamp, signature.offset_minutes),
    )
}

fn validated_signature(signature: &Signature) -> Result<git2::Signature<'static>, Error> {
    if !signature_fields_are_valid(signature) {
        return Err(commit_error(INVALID_SIGNATURE));
    }
    build_signature(signature).map_err(|_| commit_error(INVALID_SIGNATURE))
}

fn commit_error(detail: &str) -> Error {
    Error::Commit { detail: detail.to_string(), cause: CommitCause::Other }
}

fn hook_rejection_error(detail: &str) -> Error {
    Error::Commit { detail: detail.to_string(), cause: CommitCause::HookRejected }
}

pub fn staged_fingerprint(repo_path: &str) -> Result<String, Error> {
    let repo = open_repository(repo_path)?;
    let index = repo.index().map_err(|error| git_err("repo_index", error))?;
    let mut staged = Vec::new();
    for entry in index.iter() {
        staged.extend_from_slice(&entry.path);
        staged.push(0);
        staged.extend_from_slice(entry.id.as_bytes());
        staged.extend_from_slice(&entry.mode.to_be_bytes());
    }
    git2::Oid::hash_object(git2::ObjectType::Blob, &staged)
        .map(|oid| oid.to_string())
        .map_err(|error| git_err("staged_fingerprint", error))
}
