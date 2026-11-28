use git2::{ErrorCode, Repository, RepositoryState};
use shared_errors::Error;
use shared_types::{CommitIdentity, CommitOutcome, CommitRequest, Signature};
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::command_failure::bounded_failure_detail;
use crate::git_environment::{GitEnvironmentPolicy, select_repository_location};
use crate::repository::{git_err, open_repository};

const EMPTY_MESSAGE: &str = "commit message must not be empty or contain NUL";
const INVALID_SIGNATURE: &str = "commit signature is malformed";
const ACTIVE_OPERATION: &str = "repository has an active operation or unresolved conflicts";
const EMPTY_INDEX: &str = "index has no changes relative to HEAD";
const UNBORN_AMEND: &str = "cannot amend an unborn HEAD";
const MAX_OFFSET_MINUTES: i32 = 23 * 60 + 59;
const GIT: &str = "git";
const DIRECTORY_FLAG: &str = "-C";
const COMMIT: &str = "commit";
const QUIET: &str = "--quiet";
const AMEND: &str = "--amend";
const NO_VERIFY: &str = "--no-verify";
const MESSAGE_FLAG: &str = "-m";
const AUTHOR_NAME_ENV: &str = "GIT_AUTHOR_NAME";
const AUTHOR_EMAIL_ENV: &str = "GIT_AUTHOR_EMAIL";
const AUTHOR_DATE_ENV: &str = "GIT_AUTHOR_DATE";
const COMMITTER_DATE_ENV: &str = "GIT_COMMITTER_DATE";
const WORKDIR_REQUIRED: &str = "commit requires a repository worktree";
const COMMIT_FAILED: &str = "git commit failed without diagnostic output";
const MINUTES_PER_HOUR: i32 = 60;
const USER_NAME_CONFIG: &str = "user.name";
const USER_EMAIL_CONFIG: &str = "user.email";
const IDENTITY_TIMESTAMP: i64 = 0;
const IDENTITY_OFFSET_MINUTES: i32 = 0;
const INVALID_IDENTITY_ENV: &str = "commit identity environment value is not UTF-8";
const INVALID_IDENTITY_CONFIG: &str = "Git returned invalid commit identity configuration";
const GIT_CONFIG: &str = "config";
const GIT_CONFIG_GET: &str = "--get";
const CONFIG_MISSING_EXIT_CODE: i32 = 1;
const LOCAL_AUTHOR_TIME: &str = "local author time is unavailable";
const SECONDS_PER_MINUTE: i64 = 60;

pub fn current_author_signature(name: String, email: String) -> Result<Signature, Error> {
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| Error::Commit { detail: LOCAL_AUTHOR_TIME.to_owned() })?;
    let timestamp = i64::try_from(elapsed.as_secs())
        .map_err(|_| Error::Commit { detail: LOCAL_AUTHOR_TIME.to_owned() })?;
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
        return Err(Error::Commit { detail: LOCAL_AUTHOR_TIME.to_owned() });
    }
    let local = unsafe { local.assume_init() };
    let offset_minutes = i32::try_from(local.tm_gmtoff / SECONDS_PER_MINUTE)
        .map_err(|_| Error::Commit { detail: LOCAL_AUTHOR_TIME.to_owned() })?;
    let signature = Signature { name, email, timestamp, offset_minutes };
    validated_signature(&signature)?;
    Ok(signature)
}

pub fn get_commit_identity(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<Option<CommitIdentity>, Error> {
    let repo = open_repository(repo_path)?;
    let config = repo.config().map_err(|error| git_err("resolve_commit_identity", error))?;
    let name = identity_component(
        &repo,
        repo_path,
        &config,
        USER_NAME_CONFIG,
        AUTHOR_NAME_ENV,
        environment,
    )?;
    let email = identity_component(
        &repo,
        repo_path,
        &config,
        USER_EMAIL_CONFIG,
        AUTHOR_EMAIL_ENV,
        environment,
    )?;
    let (Some(name), Some(email)) = (name, email) else {
        return Ok(None);
    };
    validated_signature(&Signature {
        name: name.clone(),
        email: email.clone(),
        timestamp: IDENTITY_TIMESTAMP,
        offset_minutes: IDENTITY_OFFSET_MINUTES,
    })?;
    Ok(Some(CommitIdentity { name, email }))
}

fn identity_component(
    repo: &Repository,
    repo_path: &str,
    config: &git2::Config,
    key: &str,
    variable: &str,
    environment: GitEnvironmentPolicy,
) -> Result<Option<String>, Error> {
    if environment == GitEnvironmentPolicy::HonourCaller {
        match std::env::var(variable) {
            Ok(value) => return Ok(Some(value)),
            Err(std::env::VarError::NotPresent) => {}
            Err(std::env::VarError::NotUnicode(_)) => {
                return Err(Error::Validation { reason: INVALID_IDENTITY_ENV.to_owned() });
            }
        }
        return caller_config_identity(repo, repo_path, key);
    }
    match config.get_string(key) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err("resolve_commit_identity", error)),
    }
}

fn caller_config_identity(
    repo: &Repository,
    repo_path: &str,
    key: &str,
) -> Result<Option<String>, Error> {
    let mut command = Command::new(GIT);
    command.args([DIRECTORY_FLAG, repo_path, GIT_CONFIG, GIT_CONFIG_GET, key]);
    select_repository_location(&mut command, repo, GitEnvironmentPolicy::HonourCaller)?;
    let output = command.stdin(Stdio::null()).output().map_err(|error| Error::Git {
        operation: "resolve_commit_identity",
        detail: error.to_string(),
    })?;
    if output.status.code() == Some(CONFIG_MISSING_EXIT_CODE)
        && output.stdout.is_empty()
        && output.stderr.is_empty()
    {
        return Ok(None);
    }
    if !output.status.success() {
        return Err(Error::Git {
            operation: "resolve_commit_identity",
            detail: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    let value = String::from_utf8(output.stdout)
        .map_err(|_| Error::Validation { reason: INVALID_IDENTITY_CONFIG.to_owned() })?;
    let value = value
        .strip_suffix('\n')
        .ok_or_else(|| Error::Validation { reason: INVALID_IDENTITY_CONFIG.to_owned() })?;
    Ok(Some(value.to_owned()))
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

pub(crate) fn tree_without_intent_to_add(
    repo: &Repository,
    index: &git2::Index,
) -> Result<git2::Oid, Error> {
    let mut committed = git2::Index::new().map_err(|err| git_err("index_new", err))?;
    for entry in index.iter() {
        if entry.flags_extended & git2::IndexEntryExtendedFlag::INTENT_TO_ADD.bits() == 0 {
            committed.add(&entry).map_err(|err| git_err("index_add", err))?;
        }
    }
    committed.write_tree_to(repo).map_err(|err| git_err("index_write_tree", err))
}

pub(crate) fn staged_tree(
    repo: &Repository,
    map_git_error: impl Fn(git2::Error) -> Error,
) -> Result<git2::Tree<'_>, Error> {
    let index = repo.index().map_err(&map_git_error)?;
    let tree_oid = tree_without_intent_to_add(repo, &index)?;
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
    let repo = open_repository(repo_path)?;
    let index = repo.index().map_err(|err| git_err("repo_index", err))?;
    if repo.state() != RepositoryState::Clean || index.has_conflicts() {
        return Err(commit_error(ACTIVE_OPERATION));
    }
    let head = head_commit(&repo)?;
    if amend && head.is_none() {
        return Err(commit_error(UNBORN_AMEND));
    }
    let tree_oid = tree_without_intent_to_add(&repo, &index)?;
    let unchanged = match &head {
        Some(head) => head.tree_id() == tree_oid,
        None => repo.find_tree(tree_oid).map_err(|err| git_err("find_tree", err))?.is_empty(),
    };
    if unchanged && !amend {
        return Err(Error::Validation { reason: EMPTY_INDEX.to_owned() });
    }
    let workdir = repo.workdir().ok_or_else(|| commit_error(WORKDIR_REQUIRED))?;
    let date = git_date(&request.author);
    let mut command = Command::new(GIT);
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
    if request.no_verify {
        command.arg(NO_VERIFY);
    }
    let output = command
        .arg(MESSAGE_FLAG)
        .arg(&request.message)
        .output()
        .map_err(|error| commit_error(&error.to_string()))?;
    if !output.status.success() {
        let detail = bounded_failure_detail(&output.stdout, &output.stderr);
        return Err(commit_error(if detail.is_empty() { COMMIT_FAILED } else { &detail }));
    }
    let head = repo.head().map_err(|error| git_err("repo_head", error))?;
    let commit = head.peel_to_commit().map_err(|error| git_err("head_commit", error))?;
    Ok(CommitOutcome {
        commit_oid: commit.id().to_string(),
        stdout: Some(String::from_utf8_lossy(&output.stdout).into_owned()),
        stderr: Some(String::from_utf8_lossy(&output.stderr).into_owned()),
    })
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

fn head_commit(repo: &Repository) -> Result<Option<git2::Commit<'_>>, Error> {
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
    Error::Commit { detail: detail.to_string() }
}
