use git2::{ErrorCode, Repository, RepositoryState};
use shared_errors::{CommitCause, Error};
use shared_types::{AmendedAuthor, CommitIdentity, CommitOutcome, CommitRequest, Signature};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::commit_writer::{
    BeforeMove, CleanUp, CommitKind, CommitRequestDraft, HeadSnapshot, HookPolicy, PrepareSource,
    REBASE_MERGE_DIRECTORY, RawIdentity, commit_index_at,
};
use crate::git_environment::GitEnvironmentPolicy;
use crate::programs::hooks::HookName;
use crate::repository::{git_err, open_repository};

const EMPTY_MESSAGE: &str = "commit message must not be empty or contain NUL";
const INVALID_SIGNATURE: &str = "commit signature is malformed";
const ACTIVE_MAILBOX: &str =
    "`git am` is in progress; finish it with `git am --continue` or `git am --abort`";
const UNBORN_AMEND: &str = "cannot amend an unborn HEAD";
const MAX_OFFSET_MINUTES: i32 = 23 * 60 + 59;
const WORKDIR_REQUIRED: &str = "commit requires a repository worktree";
const LOCAL_AUTHOR_TIME: &str = "local author time is unavailable";
const SECONDS_PER_MINUTE: i64 = 60;
const MERGE_HEAD: &str = "MERGE_HEAD";
const CHERRY_PICK_HEAD: &str = "CHERRY_PICK_HEAD";
const MERGE_MESSAGE: &str = "MERGE_MSG";
const COMMIT_STATE: &str = "read_commit_state";
const REBASE_APPLY_DIRECTORY: &str = "rebase-apply";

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
    commit_identity(crate::caller_config::signature(&repo, environment, true))
}

pub fn commit_identity_outside_repositories(
    environment: GitEnvironmentPolicy,
) -> Result<Option<CommitIdentity>, Error> {
    let config = crate::caller_config::load(None, environment)?;
    commit_identity(crate::caller_config::configured_signature(&config, true))
}

fn commit_identity(
    author: Result<git2::Signature<'static>, git2::Error>,
) -> Result<Option<CommitIdentity>, Error> {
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

pub fn require_commit_identity(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    for author in [true, false] {
        crate::commit_writer::identity(&repo, environment, author, None)?;
    }
    Ok(())
}

pub fn create_commit(
    repo_path: &str,
    request: &CommitRequest,
    environment: GitEnvironmentPolicy,
) -> Result<CommitOutcome, Error> {
    write_commit(repo_path, request, None, environment, &mut |_| Ok(()))
}

pub(crate) fn create_recorded_commit(
    repo_path: &str,
    request: &CommitRequest,
    environment: GitEnvironmentPolicy,
    before_move: BeforeMove<'_>,
) -> Result<CommitOutcome, Error> {
    write_commit(repo_path, request, None, environment, before_move)
}

pub fn amend_commit(
    repo_path: &str,
    request: &CommitRequest,
    environment: GitEnvironmentPolicy,
) -> Result<CommitOutcome, Error> {
    amend_commit_as(repo_path, request, AmendedAuthor::Kept, environment)
}

pub fn amend_commit_as(
    repo_path: &str,
    request: &CommitRequest,
    author: AmendedAuthor,
    environment: GitEnvironmentPolicy,
) -> Result<CommitOutcome, Error> {
    write_commit(repo_path, request, Some(author), environment, &mut |_| Ok(()))
}

pub fn head_commit_message(repo_path: &str) -> Result<Option<String>, Error> {
    let repo = open_repository(repo_path)?;
    let snapshot = HeadSnapshot::read(&repo)?;
    let Some(oid) = snapshot.oid else {
        return Ok(None);
    };
    let commit = repo.find_commit(oid).map_err(|error| git_err("head_commit", error))?;
    Ok(Some(String::from_utf8_lossy(commit.message_raw_bytes()).into_owned()))
}

pub(crate) fn is_intent_to_add(entry: &git2::IndexEntry) -> bool {
    entry.flags_extended & git2::IndexEntryExtendedFlag::INTENT_TO_ADD.bits() != 0
}

pub(crate) fn staged_tree(
    repo: &Repository,
    map_git_error: impl Fn(git2::Error) -> Error,
) -> Result<git2::Tree<'_>, Error> {
    let index = repo.index().map_err(&map_git_error)?;
    let mut committed = git2::Index::new_ext(repo.object_format()).map_err(&map_git_error)?;
    index
        .iter()
        .filter(|entry| !is_intent_to_add(entry))
        .try_for_each(|entry| committed.add(&entry).map_err(&map_git_error))?;
    let tree_oid = committed.write_tree_to(repo).map_err(&map_git_error)?;
    repo.find_tree(tree_oid).map_err(map_git_error)
}

fn state_exists(repo: &Repository, name: &str) -> Result<bool, Error> {
    let path = repo.path().join(name);
    path.try_exists().map_err(|error| Error::Repo {
        operation: COMMIT_STATE,
        path: Some(path),
        detail: error.to_string(),
    })
}

fn picked_commit(repo: &Repository) -> Result<Option<git2::Commit<'_>>, Error> {
    match repo.find_reference(CHERRY_PICK_HEAD) {
        Ok(reference) => {
            reference.peel_to_commit().map(Some).map_err(|error| git_err(COMMIT_STATE, error))
        }
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(COMMIT_STATE, error)),
    }
}

fn refuse_amend_during_operation(repo: &Repository) -> Result<(), Error> {
    let rebasing = state_exists(repo, REBASE_MERGE_DIRECTORY)?;
    let operation = if state_exists(repo, MERGE_HEAD)? {
        "merge"
    } else if state_exists(repo, REBASE_APPLY_DIRECTORY)?
        || (rebasing && state_exists(repo, MERGE_MESSAGE)?)
    {
        "rebase"
    } else if picked_commit(repo)?.is_some() {
        "cherry-pick"
    } else {
        return Ok(());
    };
    Err(commit_error(&format!("You are in the middle of a {operation} -- cannot amend.")))
}

fn picked_author(
    repo: &Repository,
    requested: &git2::Signature<'_>,
    picked: &git2::Commit<'_>,
    environment: GitEnvironmentPolicy,
) -> Result<RawIdentity, Error> {
    match crate::caller_config::signature(repo, environment, true) {
        Ok(configured)
            if configured.name_bytes() == requested.name_bytes()
                && configured.email_bytes() == requested.email_bytes() =>
        {
            RawIdentity::from_commit_author_utf8(picked)
        }
        Ok(_) => Ok(RawIdentity::from_signature(requested)),
        Err(error) if error.code() == ErrorCode::NotFound => {
            Ok(RawIdentity::from_signature(requested))
        }
        Err(error) => Err(git_err(COMMIT_STATE, error)),
    }
}

fn typed_committer(author: &Signature, date: Option<&str>) -> Result<RawIdentity, Error> {
    let now = git2::Signature::now(&author.name, &author.email)
        .map_err(|error| git_err("resolve_commit_identity", error))?;
    let mut committer = RawIdentity::from_signature(&now);
    if let Some(date) = date {
        crate::commit_writer::set_date(&mut committer, date)?;
    }
    Ok(committer)
}

fn write_commit(
    repo_path: &str,
    request: &CommitRequest,
    amended: Option<AmendedAuthor>,
    environment: GitEnvironmentPolicy,
    before_move: BeforeMove<'_>,
) -> Result<CommitOutcome, Error> {
    let amend = amended.is_some();
    let keeps_message = amend && request.message.is_empty();
    if (!keeps_message && request.message.trim().is_empty()) || request.message.contains('\0') {
        return Err(commit_error(EMPTY_MESSAGE));
    }
    let signature = validated_signature(&request.author)?;
    let repo = crate::caller_config::open(repo_path, environment)?;
    if repo.workdir().is_none() {
        return Err(commit_error(WORKDIR_REQUIRED));
    }
    if repo.state() == RepositoryState::ApplyMailbox {
        return Err(commit_error(ACTIVE_MAILBOX));
    }
    let snapshot = HeadSnapshot::read(&repo)?;
    let head = snapshot
        .oid
        .map(|oid| repo.find_commit(oid).map_err(|error| git_err("head_commit", error)))
        .transpose()?;
    if amend && head.is_none() {
        return Err(commit_error(UNBORN_AMEND));
    }
    if amend {
        refuse_amend_during_operation(&repo)?;
    }
    let mut parents = match &head {
        Some(head) if amend => head.parent_ids().collect(),
        Some(head) => vec![head.id()],
        None => Vec::new(),
    };
    let mut extra_headers = Vec::new();
    if !amend && let Some(merge) = crate::operation_state::MergeState::read(&repo)? {
        for head in merge.heads {
            let parent = crate::merge::peeled_merge_parent(&repo, head)?;
            if !parents.contains(&parent) {
                parents.push(parent);
                extra_headers.extend(crate::merge::mergetag_header(&repo, head)?);
            }
        }
    }
    let picked = if amend || parents.len() > 1 { None } else { picked_commit(&repo)? };
    let kind = if amend {
        CommitKind::Amend
    } else if parents.len() > 1 {
        CommitKind::MergeContinue
    } else if picked.is_some() {
        CommitKind::PickContinue
    } else {
        CommitKind::New
    };
    let mut author = match (&head, &picked) {
        (Some(head), _) if amend => match amended {
            Some(AmendedAuthor::Reset) => RawIdentity::from_signature(&signature),
            Some(AmendedAuthor::Named) => {
                let kept = RawIdentity::from_commit_author_utf8(head)?;
                let named = RawIdentity::from_signature(&signature);
                RawIdentity { seconds: kept.seconds, offset: kept.offset, ..named }
            }
            Some(AmendedAuthor::Kept) | None => RawIdentity::from_commit_author_utf8(head)?,
        },
        (_, Some(picked)) => picked_author(&repo, &signature, picked, environment)?,
        _ => RawIdentity::from_signature(&signature),
    };
    if let Some(date) = request.author_date.as_deref() {
        crate::commit_writer::set_date(&mut author, date)?;
    }
    let committer = match crate::caller_config::signature(&repo, environment, false) {
        Ok(_) => None,
        Err(error) if error.code() == ErrorCode::NotFound => {
            Some(typed_committer(&request.author, request.committer_date.as_deref())?)
        }
        Err(error) => return Err(git_err("resolve_commit_identity", error)),
    };
    let message = match &head {
        Some(head) if keeps_message => head.message_raw_bytes().to_vec(),
        _ => request.message.as_bytes().to_vec(),
    };
    let written = commit_index_at(
        &repo,
        environment,
        CommitRequestDraft {
            kind,
            parents,
            author: Some(author),
            committer,
            committer_date: request.committer_date.as_deref(),
            message,
            clean_up: CleanUp::Default,
            hooks: HookPolicy {
                pre: if request.no_verify { None } else { Some(HookName::PreCommit) },
                prepare: Some(PrepareSource::Message),
                commit_msg: !request.no_verify,
                post_commit: true,
            },
            allow_empty: false,
            allow_empty_message: false,
            reflog: Vec::new(),
            extra_headers,
        },
        snapshot,
        before_move,
    )?;
    Ok(CommitOutcome {
        commit_oid: written.oid.to_string(),
        stdout: Some(String::from_utf8_lossy(&written.stdout).into_owned()),
        stderr: Some(String::from_utf8_lossy(&written.stderr).into_owned()),
    })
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

fn validated_signature(signature: &Signature) -> Result<git2::Signature<'static>, Error> {
    if !signature_fields_are_valid(signature) {
        return Err(commit_error(INVALID_SIGNATURE));
    }
    git2::Signature::new(
        &signature.name,
        &signature.email,
        &git2::Time::new(signature.timestamp, signature.offset_minutes),
    )
    .map_err(|_| commit_error(INVALID_SIGNATURE))
}

fn commit_error(detail: &str) -> Error {
    Error::Commit { detail: detail.to_string(), cause: CommitCause::Other }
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
