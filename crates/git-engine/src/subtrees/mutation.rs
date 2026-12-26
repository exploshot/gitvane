use crate::checkout_filters::guarded_checkout;
use crate::external_filter::filtered_statuses;
use std::cell::{Cell, OnceCell};
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use git2::build::{CheckoutBuilder, TreeUpdateBuilder};
use git2::{
    AutotagOption, Commit, ErrorCode, FetchOptions, FileMode, MergeOptions, ObjectType, Oid,
    PushOptions, Reference, RemoteCallbacks, RemoteRedirect, Repository, Sort, StatusOptions, Tree,
};
use shared_errors::{Error, SubtreeMutationRefusal, SubtreeTrailerRejection};
use shared_types::{
    ConfiguredSubtreeRemote, SubmoduleIssueReason, SubmoduleUrlScheme, SubtreeAddRequest,
    SubtreeEntry, SubtreeProvenanceSkips, SubtreePullRequest, SubtreePushOutcome,
    SubtreePushRequest,
};

use crate::conflicts::conflict_paths;
use crate::credentials::CredentialSource;
use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
use crate::remote_address::url_carries_credentials;
use crate::remotes::{
    DetachedPush, classify_remote_url, effective_remote_url, push_commit_to_url, push_url,
};
use crate::repository::git_err;
use crate::scan_checkpoint::{SCAN_TIME_BUDGET, deadline_only, with_deadline};
use crate::submodules::gitmodules::sanitized_url;
use crate::subtrees::trailers::{parse_subtree_split_claim, parse_subtree_trailers};

const ADD_OPERATION: &str = "add_subtree";
const PULL_OPERATION: &str = "pull_subtree";
const PUSH_OPERATION: &str = "push_subtree";
const SOURCE_OPERATION: &str = "subtree_source_url";
const HEAD_REF: &str = "HEAD";
// A private scratch ref namespace; each fetch mints its own
// unique name below so concurrent fetches on one repo never collide.
const SUBTREE_FETCH_REF_PREFIX: &str = "refs/gitvane/subtree-fetch/";
static SUBTREE_FETCH_SEQUENCE: AtomicU64 = AtomicU64::new(0);
const CHILD_GLOB_SUFFIX: &str = "/**";
const FETCH_TIME_BUDGET: Duration = Duration::from_secs(60);
const PUSH_DEADLINE_OPERATION: &str = "subtree push";
const FETCH_OPERATION: &str = "subtree fetch";
const FETCH_FAILED: &str = "subtree fetch failed";
const FORBIDDEN_FETCH_HEADERS: [&str; 6] =
    ["User-Agent", "Host", "Accept", "Content-Type", "Transfer-Encoding", "Content-Length"];
const REDACTED_FETCH_VALUE: &str = "[redacted]";
const HEADER_SUFFIX: &str = ".extraheader";
const AMBIENT_HEADER_KEY: &str = "http.extraheader";
const FETCH_URL_REWRITTEN_REASON: &str = "subtree fetch URL was rewritten";
const HTTP_PREFIX: &str = "http.";
const PUSH_URL_REWRITTEN_REASON: &str = "subtree push URL was rewritten";
const SPLIT_MESSAGE_NOT_UTF8_REASON: &str = "subtree split commit message is not UTF-8";
const FETCH_REFLOG_MESSAGE: &str = "subtree fetch";
const COMMIT_REFLOG_MESSAGE: &str = "subtree: commit fetched content";
const DIR_TRAILER_PREFIX: &str = "git-subtree-dir:";
const SPLIT_TRAILER_PREFIX: &str = "git-subtree-split:";
const MAINLINE_TRAILER_PREFIX: &str = "git-subtree-mainline:";
// GitVane extension trailer, not part of upstream git-subtree.
const REMOTE_TRAILER_PREFIX: &str = "git-subtree-remote:";
const PATH_SEPARATOR: char = '/';
const PATHSPEC_NEGATION: char = '!';
const REF_UNSAFE_CHARS: [char; 6] = [':', '*', '?', '^', '~', '['];
const REFS_PREFIX: &str = "refs/";
const GITMODULES_FILE: &str = ".gitmodules";
const GITMODULES_PATH_KEY: &str = "path";

pub fn add_subtree_with_remote(
    repo_path: &str,
    request: &SubtreeAddRequest,
    credentials: &dyn CredentialSource,
    environment: crate::GitEnvironmentPolicy,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<SubtreeEntry, Error> {
    let SubtreeAddRequest {
        prefix,
        remote_url,
        git_ref,
        squash,
        address_confirmed,
        configured_remote,
    } = request;
    let squash = *squash;
    let configured_remote = configured_remote.as_ref();
    checkpoint()?;
    let repo = crate::caller_config::open(repo_path, environment)?;
    crate::promisor::attach(&repo, environment)?;
    require_clean_operation(ADD_OPERATION, prefix, &repo)?;
    let head = existing_head_commit(ADD_OPERATION, prefix, &repo)?;
    let head_tree = head.tree().map_err(|err| git_err(ADD_OPERATION, err))?;
    let prefix_path = validated_prefix(ADD_OPERATION, prefix, &repo)?;
    require_prefix_absent(ADD_OPERATION, prefix, &head_tree, &prefix_path)?;
    require_prefix_not_submodule(ADD_OPERATION, prefix, &repo, &head_tree)?;
    require_clean_at_prefix(ADD_OPERATION, prefix, &repo)?;
    let url = validated_remote_url(ADD_OPERATION, prefix, &repo, remote_url, configured_remote)?;
    let git_ref = validated_git_ref(ADD_OPERATION, prefix, git_ref)?;
    let change = crate::open_change::OpenChange::begin(ADD_OPERATION)?;
    let signs_in = may_sign_in(ADD_OPERATION, &repo, &url, *address_confirmed)?;
    let source: &dyn CredentialSource =
        if signs_in { credentials } else { &crate::MissingCredentialSource };
    let wanted = SubtreeFetch {
        operation: ADD_OPERATION,
        prefix,
        url: &url.fetch_url,
        git_ref: &git_ref,
        configured: url.configured,
        signs_in,
        credentials: source,
        environment,
    };
    let fetched = fetch_commit(&repo, &wanted, checkpoint)?;
    let fetched_tree = fetched.tree().map_err(|err| git_err(ADD_OPERATION, err))?;

    let new_tree_oid =
        grafted_tree(ADD_OPERATION, &repo, &head_tree, &prefix_path, fetched_tree.id())?;
    let new_tree = repo.find_tree(new_tree_oid).map_err(|err| git_err(ADD_OPERATION, err))?;

    let signature = repo
        .signature()
        .map_err(|_| refused(ADD_OPERATION, prefix, SubtreeMutationRefusal::MissingIdentity))?;
    let mainline_oid = if squash { None } else { Some(head.id()) };
    let message = subtree_message(
        ADD_SUBJECT_PREFIX,
        prefix,
        fetched.id(),
        mainline_oid,
        url.trailer_hint.as_deref(),
    );
    let parents: Vec<&Commit<'_>> = if squash { vec![&head] } else { vec![&head, &fetched] };
    // Checkout before commit; HEAD must stay at the
    // pre-mutation tree while checking out, or libgit2 treats the
    // untouched worktree as conflicting with the new baseline.
    checkpoint()?;
    require_clean_at_prefix(ADD_OPERATION, prefix, &repo)?;
    let recover =
        |err| recover_or_combine(ADD_OPERATION, &repo, &head, &head_tree, &new_tree, prefix, err);
    checkout_scoped(ADD_OPERATION, &repo, &head_tree, &new_tree, prefix, recover)?;
    checkpoint().map_err(recover)?;
    let commit_oid = repo
        .commit(None, &signature, &signature, &message, &new_tree, &parents)
        .and_then(|commit| advance_head(&repo, head.id(), commit))
        .map_err(|err| recover(git_err(ADD_OPERATION, err)))?;

    change.complete();
    Ok(SubtreeEntry {
        prefix: prefix.to_string(),
        split_commit: Some(fetched.id().to_string()),
        mainline_commit: mainline_oid.map(|oid| oid.to_string()),
        remote_hint: url.trailer_hint,
        last_sync_commit: commit_oid.to_string(),
    })
}

pub fn pull_subtree_with_remote(
    repo_path: &str,
    request: &SubtreePullRequest,
    credentials: &dyn CredentialSource,
    environment: crate::GitEnvironmentPolicy,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<SubtreeEntry, Error> {
    let SubtreePullRequest {
        prefix,
        remote_url,
        git_ref,
        squash,
        address_confirmed,
        configured_remote,
    } = request;
    let squash = *squash;
    let configured_remote = configured_remote.as_ref();
    checkpoint()?;
    let repo = crate::caller_config::open(repo_path, environment)?;
    crate::promisor::attach(&repo, environment)?;
    require_clean_operation(PULL_OPERATION, prefix, &repo)?;
    let head = existing_head_commit(PULL_OPERATION, prefix, &repo)?;
    let head_tree = head.tree().map_err(|err| git_err(PULL_OPERATION, err))?;
    let prefix_path = validated_prefix(PULL_OPERATION, prefix, &repo)?;
    require_prefix_present(PULL_OPERATION, prefix, &head_tree, &prefix_path)?;
    require_clean_at_prefix(PULL_OPERATION, prefix, &repo)?;
    let previous = previous_subtree_entry(PULL_OPERATION, prefix, repo_path, &repo)?;
    let previous_split = previous
        .split_commit
        .ok_or_else(|| refused(PULL_OPERATION, prefix, SubtreeMutationRefusal::NoPriorSubtree))?;
    let previous_split_oid = crate::validation::parse_repository_oid(&repo, &previous_split)
        .map_err(|err| git_err(PULL_OPERATION, err))?;

    let url = validated_remote_url(PULL_OPERATION, prefix, &repo, remote_url, configured_remote)?;
    let git_ref = validated_git_ref(PULL_OPERATION, prefix, git_ref)?;
    let change = crate::open_change::OpenChange::begin(PULL_OPERATION)?;
    let signs_in = may_sign_in(PULL_OPERATION, &repo, &url, *address_confirmed)?;
    let source: &dyn CredentialSource =
        if signs_in { credentials } else { &crate::MissingCredentialSource };
    let wanted = SubtreeFetch {
        operation: PULL_OPERATION,
        prefix,
        url: &url.fetch_url,
        git_ref: &git_ref,
        configured: url.configured,
        signs_in,
        credentials: source,
        environment,
    };
    let fetched = fetch_commit(&repo, &wanted, checkpoint)?;
    let fetched_tree = fetched.tree().map_err(|err| git_err(PULL_OPERATION, err))?;
    let previous_split_tree =
        resolve_previous_split_tree(PULL_OPERATION, prefix, &repo, previous_split_oid)?;

    let ancestor_tree_oid =
        grafted_tree(PULL_OPERATION, &repo, &head_tree, &prefix_path, previous_split_tree.id())?;
    let ancestor_tree =
        repo.find_tree(ancestor_tree_oid).map_err(|err| git_err(PULL_OPERATION, err))?;
    let theirs_tree_oid =
        grafted_tree(PULL_OPERATION, &repo, &head_tree, &prefix_path, fetched_tree.id())?;
    let theirs_tree =
        repo.find_tree(theirs_tree_oid).map_err(|err| git_err(PULL_OPERATION, err))?;

    let merge_options = MergeOptions::new();
    let mut index = repo
        .merge_trees(&ancestor_tree, &head_tree, &theirs_tree, Some(&merge_options))
        .map_err(|err| git_err(PULL_OPERATION, err))?;
    if index.has_conflicts() {
        return Err(Error::SubtreeMergeConflict {
            prefix: prefix.to_string(),
            paths: conflict_paths(PULL_OPERATION, &index)?,
        });
    }
    let merged_tree_oid = index.write_tree_to(&repo).map_err(|err| git_err(PULL_OPERATION, err))?;
    let merged_tree =
        repo.find_tree(merged_tree_oid).map_err(|err| git_err(PULL_OPERATION, err))?;

    let signature = repo
        .signature()
        .map_err(|_| refused(PULL_OPERATION, prefix, SubtreeMutationRefusal::MissingIdentity))?;
    let mainline_oid = if squash { None } else { Some(head.id()) };
    let message = subtree_message(
        PULL_SUBJECT_PREFIX,
        prefix,
        fetched.id(),
        mainline_oid,
        url.trailer_hint.as_deref(),
    );
    let parents: Vec<&Commit<'_>> = if squash { vec![&head] } else { vec![&head, &fetched] };
    // Checkout before commit, same reasoning as add_subtree.
    checkpoint()?;
    require_clean_at_prefix(PULL_OPERATION, prefix, &repo)?;
    let recover = |err| {
        recover_or_combine(PULL_OPERATION, &repo, &head, &head_tree, &merged_tree, prefix, err)
    };
    checkout_scoped(PULL_OPERATION, &repo, &head_tree, &merged_tree, prefix, recover)?;
    checkpoint().map_err(recover)?;
    let commit_oid = repo
        .commit(None, &signature, &signature, &message, &merged_tree, &parents)
        .and_then(|commit| advance_head(&repo, head.id(), commit))
        .map_err(|err| recover(git_err(PULL_OPERATION, err)))?;

    change.complete();
    Ok(SubtreeEntry {
        prefix: prefix.to_string(),
        split_commit: Some(fetched.id().to_string()),
        mainline_commit: mainline_oid.map(|oid| oid.to_string()),
        remote_hint: url.trailer_hint,
        last_sync_commit: commit_oid.to_string(),
    })
}

pub fn subtree_push_credential_identity(
    repo_path: &str,
    request: &SubtreePushRequest,
    environment: crate::GitEnvironmentPolicy,
) -> Result<Option<crate::RemoteIdentity>, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let (address, scheme) = push_address(&repo, repo_path, request, environment)?;
    match scheme {
        SubmoduleUrlScheme::File | SubmoduleUrlScheme::Relative => Ok(None),
        _ => crate::remote_credential_identity(&address).map_err(|_| {
            refused(PUSH_OPERATION, &request.prefix, SubtreeMutationRefusal::UrlRejected)
        }),
    }
}

fn push_address(
    repo: &Repository,
    repo_path: &str,
    request: &SubtreePushRequest,
    environment: crate::GitEnvironmentPolicy,
) -> Result<(String, SubmoduleUrlScheme), Error> {
    let SubtreePushRequest { prefix, remote_url, configured_remote, .. } = request;
    let url =
        validated_remote_url(PUSH_OPERATION, prefix, repo, remote_url, configured_remote.as_ref())?;
    let address = if url.configured {
        let name = match configured_remote {
            Some(remote) => &remote.name,
            None => remote_url,
        };
        effective_remote_url(repo, repo_path, name, environment, crate::RemoteIntent::Push)?
    } else {
        let remote =
            repo.remote_anonymous(&url.fetch_url).map_err(|err| git_err(PUSH_OPERATION, err))?;
        push_url(&remote)?.to_owned()
    };
    let scheme = sanitized_url(&address)
        .map_err(|_| refused(PUSH_OPERATION, prefix, SubtreeMutationRefusal::UrlRejected))?
        .scheme;
    let local = matches!(scheme, SubmoduleUrlScheme::File | SubmoduleUrlScheme::Relative);
    if local && address != url.fetch_url {
        return Err(Error::Validation { reason: PUSH_URL_REWRITTEN_REASON.to_string() });
    }
    Ok((address, scheme))
}

pub fn push_subtree_with_remote(
    repo_path: &str,
    request: &SubtreePushRequest,
    credentials: &dyn CredentialSource,
    environment: crate::GitEnvironmentPolicy,
    transport_checkpoint: &dyn Fn(crate::TransportCheckpointPhase) -> Result<(), Error>,
) -> Result<SubtreePushOutcome, Error> {
    let SubtreePushRequest { prefix, git_ref, .. } = request;
    let phase_checkpoint = || transport_checkpoint(crate::TransportCheckpointPhase::BeforeDispatch);
    let bounded = with_deadline(&phase_checkpoint, SCAN_TIME_BUDGET, PUSH_DEADLINE_OPERATION);
    let checkpoint: &dyn Fn() -> Result<(), Error> = &bounded;
    checkpoint()?;
    let repo = crate::caller_config::open(repo_path, environment)?;
    crate::promisor::attach(&repo, environment)?;
    require_clean_operation(PUSH_OPERATION, prefix, &repo)?;
    let head = existing_head_commit(PUSH_OPERATION, prefix, &repo)?;
    let head_tree = head.tree().map_err(|err| git_err(PUSH_OPERATION, err))?;
    let prefix_path = validated_prefix(PUSH_OPERATION, prefix, &repo)?;
    require_prefix_present(PUSH_OPERATION, prefix, &head_tree, &prefix_path)?;
    let (address, scheme) = push_address(&repo, repo_path, request, environment)?;
    let destination = push_destination(PUSH_OPERATION, prefix, git_ref)?;
    let networked = match scheme {
        SubmoduleUrlScheme::File | SubmoduleUrlScheme::Relative => false,
        SubmoduleUrlScheme::Https | SubmoduleUrlScheme::Ssh | SubmoduleUrlScheme::ScpLike => true,
        SubmoduleUrlScheme::Http | SubmoduleUrlScheme::Git => {
            return Err(refused(
                PUSH_OPERATION,
                prefix,
                SubtreeMutationRefusal::UrlUnsupportedForm,
            ));
        }
    };
    let (split, skipped) =
        split_prefix_history(PUSH_OPERATION, prefix, &repo, &head, &prefix_path, checkpoint)?;
    checkpoint()?;
    let checkpoint: &dyn Fn() -> Result<(), Error> = &phase_checkpoint;
    let unchecked = if networked {
        push_commit_to_url(
            &repo,
            DetachedPush {
                url: &address,
                lfs_allowed: &request.lfs_allowed,
                oid: split,
                destination_ref: &destination,
                environment,
            },
            credentials,
            &|phase| {
                checkpoint()?;
                transport_checkpoint(phase)
            },
        )?
    } else {
        transport_checkpoint(crate::TransportCheckpointPhase::PushBeforeUpload)?;
        let content = crate::lfs_push::LfsPush {
            remote_name: None,
            url: &address,
            destination_ref: &destination,
            tip: split,
            advertised: &[],
            allowed: &request.lfs_allowed,
            environment,
        };
        let unchecked = crate::lfs_push::upload_or_refuse(&repo, &content, checkpoint)?;
        push_split_ref(PUSH_OPERATION, &repo, &address, &format!("{split}:{destination}"))?;
        unchecked
    };
    checkpoint()?;
    let warnings = unchecked.into_iter().collect();
    Ok(SubtreePushOutcome { split_commit: split.to_string(), skipped, warnings })
}

fn push_destination(operation: &'static str, prefix: &str, git_ref: &str) -> Result<String, Error> {
    let validated = validated_git_ref(operation, prefix, git_ref)?;
    if validated == HEAD_REF || is_hex_object_id(&validated) {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::RefInvalid));
    }
    if !validated.starts_with(REFS_PREFIX) {
        return Ok(format!("{LOCAL_BRANCH_REF_PREFIX}{validated}"));
    }
    if validated.starts_with(LOCAL_BRANCH_REF_PREFIX) {
        return Ok(validated);
    }
    Err(refused(operation, prefix, SubtreeMutationRefusal::RefInvalid))
}

fn push_split_ref(
    operation: &'static str,
    repo: &Repository,
    url: &str,
    refspec: &str,
) -> Result<(), Error> {
    let mut remote = repo.remote_anonymous_effective(url).map_err(|err| git_err(operation, err))?;
    let rejection = Rc::new(Cell::new(None));
    let reported = Rc::clone(&rejection);
    let mut callbacks = RemoteCallbacks::new();
    callbacks.push_update_reference(move |_reference, status| {
        if let Some(reason) = status {
            reported.set(Some(reason.to_owned()));
        }
        Ok(())
    });
    let mut options = PushOptions::new();
    options.remote_callbacks(callbacks);
    remote.push(&[refspec], Some(&mut options)).map_err(|err| git_err(operation, err))?;
    match rejection.take() {
        Some(detail) => Err(Error::Git { operation, detail }),
        None => Ok(()),
    }
}

enum SplitStep {
    Done(Option<Oid>),
    Needs(Vec<Oid>),
}

struct SplitScope<'a> {
    operation: &'static str,
    prefix: &'a str,
    repo: &'a Repository,
    prefix_path: &'a Path,
    foreign_upstream: HashMap<Oid, Rc<str>>,
    checkpoint: &'a dyn Fn() -> Result<(), Error>,
}

fn split_prefix_history(
    operation: &'static str,
    prefix: &str,
    repo: &Repository,
    head: &Commit<'_>,
    prefix_path: &Path,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(Oid, SubtreeProvenanceSkips), Error> {
    let (foreign_upstream, skipped) =
        foreign_upstream_history(operation, prefix, repo, head.id(), checkpoint)?;
    let scope = SplitScope { operation, prefix, repo, prefix_path, foreign_upstream, checkpoint };
    let mut mapped: HashMap<Oid, Option<Oid>> = HashMap::new();
    let mut pending = vec![head.id()];
    while let Some(&oid) = pending.last() {
        checkpoint()?;
        if mapped.contains_key(&oid) {
            pending.pop();
            continue;
        }
        let commit = repo.find_commit(oid).map_err(|err| git_err(operation, err))?;
        match split_step(&scope, &commit, &mapped)? {
            SplitStep::Done(split) => {
                mapped.insert(oid, split);
                pending.pop();
                if mapped.len() > super::MAX_SUBTREE_WALK_COMMITS {
                    return Err(refused(
                        operation,
                        prefix,
                        SubtreeMutationRefusal::HistoryIncomplete,
                    ));
                }
            }
            SplitStep::Needs(parents) => pending.extend(parents),
        }
    }
    let split = mapped
        .get(&head.id())
        .copied()
        .flatten()
        .ok_or_else(|| refused(operation, prefix, SubtreeMutationRefusal::NoPriorSubtree))?;
    Ok((split, skipped))
}

fn split_step(
    scope: &SplitScope<'_>,
    commit: &Commit<'_>,
    mapped: &HashMap<Oid, Option<Oid>>,
) -> Result<SplitStep, Error> {
    let SplitScope { operation, prefix, repo, prefix_path, .. } = *scope;
    let tree_id = match commit.tree().map_err(|err| git_err(operation, err))?.get_path(prefix_path)
    {
        Ok(entry) if entry.kind() == Some(ObjectType::Tree) => entry.id(),
        Ok(_) => return Ok(SplitStep::Done(None)),
        Err(err) if err.code() == ErrorCode::NotFound => return Ok(SplitStep::Done(None)),
        Err(err) => return Err(git_err(operation, err)),
    };
    let trailers = parse_subtree_trailers(&commit.id().to_string(), commit.message_bytes())?;
    let recorded = match trailers
        .filter(|trailers| trailers.prefix == prefix)
        .and_then(|trailers| trailers.split_commit)
    {
        Some(recorded) => {
            let recorded = crate::validation::parse_repository_oid(repo, &recorded)
                .map_err(|err| git_err(operation, err))?;
            let recorded_tree = verified_split_tree_id(operation, prefix, repo, commit, recorded)?;
            require_split_history_off_mainline(scope, commit, recorded)?;
            if recorded_tree == tree_id {
                return Ok(SplitStep::Done(Some(recorded)));
            }
            Some(recorded)
        }
        None => None,
    };
    let unmapped: Vec<Oid> = commit
        .parent_ids()
        .filter(|parent| Some(*parent) != recorded && !mapped.contains_key(parent))
        .collect();
    if !unmapped.is_empty() {
        return Ok(SplitStep::Needs(unmapped));
    }
    let mut parents: Vec<Commit<'_>> = Vec::new();
    let synthesized = commit
        .parent_ids()
        .filter(|parent| Some(*parent) != recorded)
        .filter_map(|parent| mapped.get(&parent).copied().flatten())
        .chain(recorded);
    for split in synthesized {
        if parents.iter().all(|kept| kept.id() != split) {
            parents.push(repo.find_commit(split).map_err(|err| git_err(operation, err))?);
        }
    }
    if let Some(unchanged) = parents.iter().find(|parent| parent.tree_id() == tree_id) {
        return Ok(SplitStep::Done(Some(unchanged.id())));
    }
    let message = commit
        .message()
        .map_err(|_| Error::Git { operation, detail: SPLIT_MESSAGE_NOT_UTF8_REASON.to_string() })?;
    let tree = repo.find_tree(tree_id).map_err(|err| git_err(operation, err))?;
    let parent_refs: Vec<&Commit<'_>> = parents.iter().collect();
    repo.commit(None, &commit.author(), &commit.committer(), message, &tree, &parent_refs)
        .map(|created| SplitStep::Done(Some(created)))
        .map_err(|err| git_err(operation, err))
}

fn verified_split_tree_id(
    operation: &'static str,
    prefix: &str,
    repo: &Repository,
    carrier: &Commit<'_>,
    recorded: Oid,
) -> Result<Oid, Error> {
    let forged = || forged_split(carrier);
    let object = match repo.find_object(recorded, None) {
        Ok(object) => object,
        Err(err) if err.code() == ErrorCode::NotFound => {
            return Err(refused(operation, prefix, SubtreeMutationRefusal::SplitCommitMissing));
        }
        Err(err) => return Err(git_err(operation, err)),
    };
    let split = object.into_commit().map_err(|_| forged())?;
    if carrier.parent_ids().next() == Some(recorded) {
        return Err(forged());
    }
    Ok(split.tree_id())
}

fn forged_split(carrier: &Commit<'_>) -> Error {
    Error::SubtreeTrailerMalformed {
        commit_oid: carrier.id().to_string(),
        reason: SubtreeTrailerRejection::SplitCommitInvalid,
    }
}

fn history_from(
    operation: &'static str,
    repo: &Repository,
    starts: &[Oid],
    first_parent_only: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<Oid>, Error> {
    let mut walk = repo.revwalk().map_err(|err| git_err(operation, err))?;
    if first_parent_only {
        walk.simplify_first_parent().map_err(|err| git_err(operation, err))?;
    }
    for start in starts {
        walk.push(*start).map_err(|err| git_err(operation, err))?;
    }
    let mut history = Vec::new();
    for step in walk {
        checkpoint()?;
        history.push(step.map_err(|err| git_err(operation, err))?);
    }
    Ok(history)
}

fn foreign_upstream_history(
    operation: &'static str,
    prefix: &str,
    repo: &Repository,
    head: Oid,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<(HashMap<Oid, Rc<str>>, SubtreeProvenanceSkips), Error> {
    let mut skipped = SubtreeProvenanceSkips::default();
    let mut starts = vec![head];
    for reference in repo.references().map_err(|err| git_err(operation, err))? {
        let reference = reference.map_err(|err| git_err(operation, err))?;
        if crate::ref_ledger::is_recovery_ref_bytes(reference.name_bytes()) {
            continue;
        }
        match reference.peel_to_commit() {
            Ok(tip) => starts.push(tip.id()),
            Err(err)
                if matches!(
                    err.code(),
                    ErrorCode::NotFound | ErrorCode::Peel | ErrorCode::InvalidSpec
                ) =>
            {
                skipped.unpeelable_refs += 1
            }
            Err(err) => return Err(git_err(operation, err)),
        }
    }
    let mut tips: Vec<(Rc<str>, Oid)> = Vec::new();
    for oid in history_from(operation, repo, &starts, false, checkpoint)? {
        checkpoint()?;
        let commit = repo.find_commit(oid).map_err(|err| git_err(operation, err))?;
        let trailers = match parse_subtree_split_claim(&oid.to_string(), commit.message_bytes()) {
            Ok(Some(trailers)) => trailers,
            Ok(None) => continue,
            Err(Error::SubtreeTrailerMalformed { .. }) => {
                skipped.malformed_trailers += 1;
                continue;
            }
            Err(err) => return Err(err),
        };
        let Some(split) = trailers.split_commit.filter(|_| trailers.prefix != prefix) else {
            continue;
        };
        let owner: Rc<str> = Rc::from(trailers.prefix);
        let split = crate::validation::parse_repository_oid(repo, &split)
            .map_err(|err| git_err(operation, err))?;
        match repo.find_commit(split) {
            Ok(_) => tips.push((owner, split)),
            Err(err) if err.code() == ErrorCode::NotFound => skipped.missing_split_tips += 1,
            Err(err) => return Err(git_err(operation, err)),
        }
    }
    Ok((owned_history(operation, repo, in_stable_owner_order(tips), checkpoint)?, skipped))
}

fn in_stable_owner_order(mut tips: Vec<(Rc<str>, Oid)>) -> Vec<(Rc<str>, Oid)> {
    tips.sort_by(|left, right| left.0.cmp(&right.0));
    tips
}

fn owned_history(
    operation: &'static str,
    repo: &Repository,
    tips: Vec<(Rc<str>, Oid)>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<HashMap<Oid, Rc<str>>, Error> {
    let mut owners: HashMap<Oid, Rc<str>> = HashMap::new();
    let mut queue = VecDeque::new();
    for (owner, tip) in tips {
        if let Entry::Vacant(slot) = owners.entry(tip) {
            slot.insert(Rc::clone(&owner));
            queue.push_back((tip, owner));
        }
    }
    while let Some((oid, owner)) = queue.pop_front() {
        checkpoint()?;
        let commit = repo.find_commit(oid).map_err(|err| git_err(operation, err))?;
        for parent in commit.parent_ids() {
            if let Entry::Vacant(slot) = owners.entry(parent) {
                slot.insert(Rc::clone(&owner));
                queue.push_back((parent, Rc::clone(&owner)));
            }
        }
    }
    Ok(owners)
}

fn require_split_history_off_mainline(
    scope: &SplitScope<'_>,
    carrier: &Commit<'_>,
    recorded: Oid,
) -> Result<(), Error> {
    let SplitScope { operation, repo, checkpoint, .. } = *scope;
    let recorded_history = history_from(operation, repo, &[recorded], false, checkpoint)?;
    if let Some(owner_prefix) =
        recorded_history.iter().find_map(|oid| scope.foreign_upstream.get(oid))
    {
        return Err(Error::SubtreeUpstreamShared {
            prefix: scope.prefix.to_string(),
            owner_prefix: owner_prefix.to_string(),
        });
    }
    if let Some(mainline_parent) = carrier.parent_ids().next() {
        match repo.merge_base(mainline_parent, recorded) {
            Ok(_) => {}
            Err(err) if err.code() == ErrorCode::NotFound => return Ok(()),
            Err(err) => return Err(git_err(operation, err)),
        }
    }
    let mainline = history_from(operation, repo, &[carrier.id()], true, checkpoint)?;
    let mainline: HashSet<Oid> = mainline.into_iter().collect();
    if recorded_history.iter().any(|oid| mainline.contains(oid)) {
        return Err(forged_split(carrier));
    }
    Ok(())
}

const ADD_SUBJECT_PREFIX: &str = "Add";
const PULL_SUBJECT_PREFIX: &str = "Merge";

fn subtree_message(
    subject: &str,
    prefix: &str,
    fetched_oid: Oid,
    mainline_oid: Option<Oid>,
    remote_hint: Option<&str>,
) -> String {
    let mut message = format!("{subject} '{prefix}/' from commit '{fetched_oid}'\n\n");
    message.push_str(&format!("{DIR_TRAILER_PREFIX} {prefix}\n"));
    if let Some(mainline_oid) = mainline_oid {
        message.push_str(&format!("{MAINLINE_TRAILER_PREFIX} {mainline_oid}\n"));
    }
    message.push_str(&format!("{SPLIT_TRAILER_PREFIX} {fetched_oid}\n"));
    if let Some(remote_hint) = remote_hint {
        message.push_str(&format!("{REMOTE_TRAILER_PREFIX} {remote_hint}\n"));
    }
    message
}

fn refused(operation: &'static str, prefix: &str, reason: SubtreeMutationRefusal) -> Error {
    Error::SubtreeMutationRefused { operation, prefix: prefix.to_string(), reason }
}

fn require_clean_operation(
    operation: &'static str,
    prefix: &str,
    repo: &Repository,
) -> Result<(), Error> {
    if crate::sequence_state::repository_operation_in_progress(repo)? {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::OperationInProgress));
    }
    Ok(())
}

fn advance_head(repo: &Repository, previous: Oid, commit: Oid) -> Result<Oid, git2::Error> {
    let head = repo.head()?;
    repo.reference_matching(head.name()?, commit, true, previous, COMMIT_REFLOG_MESSAGE)?;
    Ok(commit)
}

fn existing_head_commit<'repo>(
    operation: &'static str,
    prefix: &str,
    repo: &'repo Repository,
) -> Result<Commit<'repo>, Error> {
    match repo.head() {
        Ok(head) => head.peel_to_commit().map_err(|err| git_err(operation, err)),
        Err(err) if err.code() == ErrorCode::UnbornBranch => {
            Err(refused(operation, prefix, SubtreeMutationRefusal::UnbornHead))
        }
        Err(err) => Err(git_err(operation, err)),
    }
}

fn validated_prefix(
    operation: &'static str,
    prefix: &str,
    repo: &Repository,
) -> Result<PathBuf, Error> {
    if prefix.is_empty() {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::PrefixEscapesRoot));
    }
    if prefix.ends_with(PATH_SEPARATOR) {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::PrefixTrailingSlash));
    }
    if prefix.contains('\\') {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::PrefixContainsBackslash));
    }
    if prefix.starts_with(PATHSPEC_NEGATION) {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::PrefixNegatesPathspec));
    }
    let candidate = Path::new(prefix);
    if candidate.is_absolute() {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::PrefixAbsolute));
    }
    for component in candidate.components() {
        if !matches!(component, Component::Normal(_)) {
            return Err(refused(operation, prefix, SubtreeMutationRefusal::PrefixEscapesRoot));
        }
    }
    require_no_symlink_components(operation, prefix, repo, candidate)?;
    Ok(candidate.to_path_buf())
}

fn require_no_symlink_components(
    operation: &'static str,
    prefix: &str,
    repo: &Repository,
    prefix_path: &Path,
) -> Result<(), Error> {
    let workdir = repo.workdir().ok_or_else(|| {
        refused(operation, prefix, SubtreeMutationRefusal::WorkingTreeUnavailable)
    })?;
    let mut walked = workdir.to_path_buf();
    for component in prefix_path.components() {
        walked.push(component);
        match std::fs::symlink_metadata(&walked) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(refused(
                    operation,
                    prefix,
                    SubtreeMutationRefusal::PrefixComponentIsSymlink,
                ));
            }
            Ok(_) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return Err(Error::Git { operation, detail: err.to_string() }),
        }
    }
    Ok(())
}

fn require_prefix_absent(
    operation: &'static str,
    prefix: &str,
    head_tree: &Tree<'_>,
    prefix_path: &Path,
) -> Result<(), Error> {
    match head_tree.get_path(prefix_path) {
        Ok(_) => Err(refused(operation, prefix, SubtreeMutationRefusal::PrefixAlreadyExists)),
        Err(err) if err.code() == ErrorCode::NotFound => Ok(()),
        Err(err) => Err(git_err(operation, err)),
    }
}

fn require_prefix_present(
    operation: &'static str,
    prefix: &str,
    head_tree: &Tree<'_>,
    prefix_path: &Path,
) -> Result<(), Error> {
    match head_tree.get_path(prefix_path) {
        Ok(entry) if entry.filemode() == i32::from(FileMode::Commit) => {
            Err(refused(operation, prefix, SubtreeMutationRefusal::PrefixIsSubmodule))
        }
        Ok(entry) if entry.filemode() == i32::from(FileMode::Tree) => Ok(()),
        Ok(_) => Err(refused(operation, prefix, SubtreeMutationRefusal::NoPriorSubtree)),
        Err(err) if err.code() == ErrorCode::NotFound => {
            Err(refused(operation, prefix, SubtreeMutationRefusal::NoPriorSubtree))
        }
        Err(err) => Err(git_err(operation, err)),
    }
}

fn require_clean_at_prefix(
    operation: &'static str,
    prefix: &str,
    repo: &Repository,
) -> Result<(), Error> {
    let literal_prefix = literal_pathspec_segment(prefix);
    let mut options = StatusOptions::new();
    options.pathspec(literal_prefix.clone()).map_err(|err| git_err(operation, err))?;
    options
        .pathspec(format!("{literal_prefix}{CHILD_GLOB_SUFFIX}"))
        .map_err(|err| git_err(operation, err))?
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(false)
        .exclude_submodules(true)
        .update_index(false);
    let statuses = filtered_statuses(repo, operation, &mut options)?;
    if !statuses.is_empty() {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::DirtyWorktree));
    }
    Ok(())
}

struct RemoteUrl {
    fetch_url: String,
    trailer_hint: Option<String>,
    configured: bool,
}

pub struct SubtreeSource {
    pub url: String,
    pub configured_remote: Option<ConfiguredSubtreeRemote>,
}

pub fn subtree_source(
    repo_path: &str,
    remote_url: &str,
    environment: crate::GitEnvironmentPolicy,
) -> Result<SubtreeSource, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let (url, configured) = resolved_remote_url(SOURCE_OPERATION, &repo, remote_url)?;
    let configured_remote = configured
        .then(|| ConfiguredSubtreeRemote { name: remote_url.to_owned(), url: url.clone() });
    Ok(SubtreeSource { url, configured_remote })
}

fn resolved_remote_url(
    operation: &'static str,
    repo: &Repository,
    remote_url: &str,
) -> Result<(String, bool), Error> {
    let names = repo.remotes().map_err(|error| git_err(operation, error))?;
    let mut configured = false;
    for name in names.iter() {
        if name.map_err(|error| git_err(operation, error))? == remote_url {
            configured = true;
        }
    }
    let source = if configured {
        let remote = repo.find_remote(remote_url).map_err(|error| git_err(operation, error))?;
        remote.url().map_err(|error| git_err(operation, error))?.to_owned()
    } else {
        remote_url.to_owned()
    };
    Ok((source, configured))
}

fn validated_remote_url(
    operation: &'static str,
    prefix: &str,
    repo: &Repository,
    remote_url: &str,
    configured_remote: Option<&ConfiguredSubtreeRemote>,
) -> Result<RemoteUrl, Error> {
    let (source, configured) = match configured_remote {
        Some(remote) => {
            let (configured_url, configured) = resolved_remote_url(operation, repo, &remote.name)?;
            if !configured || configured_url != remote.url || remote_url != remote.url {
                return Err(refused(operation, prefix, SubtreeMutationRefusal::UrlRejected));
            }
            (configured_url, true)
        }
        None => resolved_remote_url(operation, repo, remote_url)?,
    };
    if url_carries_credentials(&source) {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::UrlCredentials));
    }
    match sanitized_url(&source) {
        Ok(url) => {
            if url.redacted {
                return Err(refused(operation, prefix, SubtreeMutationRefusal::UrlRejected));
            }
            if !matches!(url.scheme, SubmoduleUrlScheme::File | SubmoduleUrlScheme::Relative)
                && classify_remote_url(&url.display, None).is_err()
            {
                return Err(refused(operation, prefix, SubtreeMutationRefusal::UrlRejected));
            }
            let trailer_hint = match url.scheme {
                SubmoduleUrlScheme::File | SubmoduleUrlScheme::Relative => None,
                _ => Some(url.display.clone()),
            };
            Ok(RemoteUrl { fetch_url: url.display, trailer_hint, configured })
        }
        Err(SubmoduleIssueReason::UrlUnsupportedForm) => {
            Err(refused(operation, prefix, SubtreeMutationRefusal::UrlUnsupportedForm))
        }
        Err(_) => Err(refused(operation, prefix, SubtreeMutationRefusal::UrlRejected)),
    }
}

fn is_hex_object_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= crate::validation::MAX_OID_HEX_LEN
        && value.chars().all(|ch| ch.is_ascii_hexdigit())
}

fn validated_git_ref(
    operation: &'static str,
    prefix: &str,
    git_ref: &str,
) -> Result<String, Error> {
    if git_ref.is_empty() || git_ref.chars().any(|ch| ch.is_whitespace() || ch.is_control()) {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::RefInvalid));
    }
    if git_ref.starts_with('+')
        || git_ref.starts_with('-')
        || git_ref.chars().any(|ch| REF_UNSAFE_CHARS.contains(&ch))
    {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::RefInvalid));
    }
    if git_ref == HEAD_REF {
        return Ok(HEAD_REF.to_string());
    }
    if is_hex_object_id(git_ref) {
        return Ok(git_ref.to_string());
    }
    if git_ref.starts_with(REFS_PREFIX) {
        if !Reference::is_valid_name(git_ref) {
            return Err(refused(operation, prefix, SubtreeMutationRefusal::RefInvalid));
        }
        return Ok(git_ref.to_string());
    }
    let qualified_for_validation = format!("{LOCAL_BRANCH_REF_PREFIX}{git_ref}");
    if !Reference::is_valid_name(&qualified_for_validation) {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::RefInvalid));
    }
    Ok(git_ref.to_string())
}

fn may_sign_in(
    operation: &'static str,
    repo: &Repository,
    url: &RemoteUrl,
    address_confirmed: bool,
) -> Result<bool, Error> {
    if address_confirmed || url.configured {
        return Ok(true);
    }
    let names = repo.remotes().map_err(|error| git_err(operation, error))?;
    Ok(names.iter().any(|name| {
        matches!(name, Ok(name) if matches!(
            repo.find_remote(name),
            Ok(remote) if matches!(remote.url(), Ok(address) if address == url.fetch_url)
        ))
    }))
}

pub(super) struct SubtreeFetch<'a> {
    pub(super) operation: &'static str,
    pub(super) prefix: &'a str,
    pub(super) url: &'a str,
    pub(super) git_ref: &'a str,
    pub(super) configured: bool,
    pub(super) signs_in: bool,
    pub(super) credentials: &'a dyn CredentialSource,
    pub(super) environment: crate::GitEnvironmentPolicy,
}

fn fetch_commit<'repo>(
    repo: &'repo Repository,
    wanted: &SubtreeFetch<'_>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Commit<'repo>, Error> {
    checkpoint()?;
    let fetched_oid = perform_fetch(repo, wanted, checkpoint)?;
    repo.find_commit(fetched_oid).map_err(|err| git_err(wanted.operation, err))
}

fn subtree_fetch_ref_name() -> String {
    let sequence = SUBTREE_FETCH_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!("{SUBTREE_FETCH_REF_PREFIX}{}-{sequence}", std::process::id())
}

fn fetch_headers(
    operation: &'static str,
    repo: &Repository,
    destination: &str,
    configured: bool,
) -> Result<Vec<String>, Error> {
    let fault = |_| Error::Git { operation, detail: FETCH_FAILED.to_owned() };
    let config = repo.config().map_err(fault)?;
    let mut entries = config.entries(None).map_err(fault)?;
    let mut selected = Vec::new();
    let mut best = (0, 0, false);
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(fault)?;
        let name = entry.name().map_err(fault)?;
        let normalized = name.to_ascii_lowercase();
        if !normalized.starts_with(HTTP_PREFIX) || !normalized.ends_with(HEADER_SUFFIX) {
            continue;
        }
        let score = if normalized == AMBIENT_HEADER_KEY {
            configured.then_some((0, 0, false))
        } else {
            let scope = &name[HTTP_PREFIX.len()..name.len() - HEADER_SUFFIX.len()];
            header_scope_match(scope, destination)
        };
        let Some(score) = score else {
            continue;
        };
        if score < best {
            continue;
        }
        best = score;
        let value = entry.value().map_err(fault)?;
        if !entry.has_value() || !valid_fetch_header(value) {
            return Err(Error::Git { operation, detail: FETCH_FAILED.to_owned() });
        }
        if value.is_empty() {
            selected.clear();
        } else {
            selected.push(value.to_owned());
        }
    }
    Ok(selected)
}

fn valid_fetch_header(value: &str) -> bool {
    if value.is_empty() {
        return true;
    }
    if value.chars().any(char::is_control) {
        return false;
    }
    let Some((name, _)) = value.split_once(':') else {
        return false;
    };
    !name.is_empty() && !FORBIDDEN_FETCH_HEADERS.iter().any(|header| header.starts_with(name))
}

fn header_scope_match(scope: &str, destination: &str) -> Option<(usize, usize, bool)> {
    let (Ok(scope), Ok(destination)) = (url::Url::parse(scope), url::Url::parse(destination))
    else {
        return None;
    };
    let scope_host = scope.host_str()?;
    let destination_host = destination.host_str()?;
    let mut destination_labels = destination_host.split('.');
    let host_matches = scope_host.split('.').all(|label| {
        matches!(destination_labels.next(), Some(actual) if label == actual || (label == "*" && !actual.is_empty()))
    }) && destination_labels.next().is_none();
    if scope.scheme() != destination.scheme()
        || !host_matches
        || scope.port_or_known_default() != destination.port_or_known_default()
        || (!scope.username().is_empty() && scope.username() != destination.username())
        || scope.password().is_some()
        || scope.query().is_some()
        || scope.fragment().is_some()
    {
        return None;
    }
    let path = scope.path();
    let path = if path.ends_with(PATH_SEPARATOR) { &path[..path.len() - 1] } else { path };
    let remainder = destination.path().strip_prefix(path)?;
    (remainder.is_empty() || remainder.starts_with(PATH_SEPARATOR)).then_some((
        scope_host.len(),
        path.len() + 1,
        !scope.username().is_empty(),
    ))
}

fn without_headers(mut error: Error, headers: &[&str]) -> Error {
    if let Error::Git { detail, .. } | Error::GitContention { detail, .. } = &mut error {
        for &header in headers {
            *detail = detail.replace(header, REDACTED_FETCH_VALUE);
            if let Some((_, value)) = header.split_once(':') {
                let value = value.trim();
                if !value.is_empty() {
                    *detail = detail.replace(value, REDACTED_FETCH_VALUE);
                    for token in value.split_whitespace() {
                        *detail = detail.replace(token, REDACTED_FETCH_VALUE);
                    }
                }
            }
        }
        *detail = crate::remote_guard::scrub_userinfo(detail);
    }
    error
}

pub(super) fn perform_fetch(
    repo: &Repository,
    wanted: &SubtreeFetch<'_>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Oid, Error> {
    let &SubtreeFetch { operation, prefix, url, git_ref, configured, .. } = wanted;
    let transfer_clock = OnceCell::new();
    let transferring = || -> Result<(), Error> {
        transfer_clock.get_or_init(|| deadline_only(FETCH_TIME_BUDGET, FETCH_OPERATION))()?;
        checkpoint()
    };
    checkpoint()?;
    let fault = |_| Error::Git { operation, detail: FETCH_FAILED.to_owned() };
    let source = sanitized_url(url)
        .map_err(|_| refused(operation, prefix, SubtreeMutationRefusal::UrlRejected))?;
    if source.redacted {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::UrlRejected));
    }
    let over_ssh = matches!(source.scheme, SubmoduleUrlScheme::Ssh | SubmoduleUrlScheme::ScpLike);
    if over_ssh && !wanted.signs_in {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::UrlUnconfirmed));
    }
    let mut remote = repo.remote_anonymous(url).map_err(fault)?;
    if remote.url().map_err(fault)? != url {
        return Err(Error::Validation { reason: FETCH_URL_REWRITTEN_REASON.to_owned() });
    }
    let headers =
        if over_ssh { Vec::new() } else { fetch_headers(operation, repo, url, configured)? };
    let headers: Vec<&str> = headers.iter().map(String::as_str).collect();
    let failure = Cell::new(None);
    let check = || crate::remotes::continue_transport(checkpoint, &failure);
    let cancelled = || !crate::remotes::continue_transport(checkpoint, &failure);
    let receive = || crate::remotes::continue_transport(&transferring, &failure);
    let phase_checkpoint = |_| checkpoint();
    let context = crate::remotes::SshContext {
        cancelled: Some(&cancelled),
        checkpoint: Some(&phase_checkpoint),
        ..crate::remotes::SshContext::new(repo, wanted.environment)
    };
    let session = crate::remotes::RemoteSession::open(
        url,
        wanted.credentials,
        crate::RemoteIntent::Fetch,
        context,
    )?;
    let (mut callbacks, proxy) = session.connection_options(&remote, crate::RemoteIntent::Fetch)?;
    let mut options = FetchOptions::new();
    options
        .follow_redirects(RemoteRedirect::None)
        .proxy_options(proxy)
        .download_tags(AutotagOption::None)
        .update_fetchhead(false)
        .custom_headers(&headers)
        .map_err(fault)?;
    callbacks.transfer_progress(|_| receive());
    callbacks.sideband_progress(|_| receive());
    options.remote_callbacks(callbacks);

    let ref_name = subtree_fetch_ref_name();
    let refspec = format!("+{git_ref}:{ref_name}");
    let fetch_outcome = remote.fetch_with_checkpoint(
        &[refspec.as_str()],
        Some(&mut options),
        Some(FETCH_REFLOG_MESSAGE),
        check,
    );
    let outcome = if let Some(error) = failure.take() {
        Err(error)
    } else {
        match fetch_outcome {
            Ok(()) => checkpoint().and_then(|_| match repo.refname_to_id(&ref_name) {
                Ok(oid) => Ok(oid),
                Err(err) if err.code() == ErrorCode::NotFound => {
                    Err(Error::GitRefNotFound { operation, git_ref: git_ref.to_string() })
                }
                Err(err) => Err(git_err(operation, err)),
            }),
            Err(error) => {
                let reported = if session.credential_attempted() {
                    session.error(operation, error)
                } else {
                    git_err(operation, error)
                };
                Err(without_headers(reported, &headers))
            }
        }
    };
    let outcome = outcome.and_then(|oid| {
        if session.credential_attempted() {
            session.authenticated()?;
        }
        Ok(oid)
    });
    combine_with_ref_cleanup(operation, prefix, repo, &ref_name, outcome)
}

fn delete_subtree_fetch_ref(
    operation: &'static str,
    repo: &Repository,
    ref_name: &str,
) -> Result<(), Error> {
    match repo.find_reference(ref_name) {
        Ok(reference) => crate::ref_transaction::delete_reference(
            repo,
            &reference,
            crate::GitEnvironmentPolicy::ScrubInherited,
        ),
        Err(err) if err.code() == ErrorCode::NotFound => Ok(()),
        Err(err) => Err(git_err(operation, err)),
    }
}

fn combine_with_ref_cleanup(
    operation: &'static str,
    prefix: &str,
    repo: &Repository,
    ref_name: &str,
    outcome: Result<Oid, Error>,
) -> Result<Oid, Error> {
    let cleanup = delete_subtree_fetch_ref(operation, repo, ref_name);
    match (outcome, cleanup) {
        (Ok(oid), Ok(())) => Ok(oid),
        (Ok(_), Err(cleanup_err)) => Err(cleanup_err),
        (Err(err), Ok(())) => Err(err),
        (Err(err), Err(cleanup_err)) => Err(Error::SubtreeRollbackFailed {
            operation,
            prefix: prefix.to_string(),
            original: Box::new(err),
            rollback_detail: cleanup_err.to_string(),
        }),
    }
}

fn rollback_prefix(
    operation: &'static str,
    repo: &Repository,
    head: &Commit<'_>,
    head_tree: &Tree<'_>,
    applied_tree: &Tree<'_>,
    prefix: &str,
) -> Result<(), Error> {
    checkout_scoped(operation, repo, applied_tree, head_tree, prefix, std::convert::identity)?;
    let literal_prefix = literal_pathspec_segment(prefix);
    let child_glob = format!("{literal_prefix}{CHILD_GLOB_SUFFIX}");
    repo.reset_default(Some(head.as_object()), [literal_prefix, child_glob])
        .map_err(|err| git_err(operation, err))
}

fn recover_or_combine(
    operation: &'static str,
    repo: &Repository,
    head: &Commit<'_>,
    head_tree: &Tree<'_>,
    applied_tree: &Tree<'_>,
    prefix: &str,
    original: Error,
) -> Error {
    match rollback_prefix(operation, repo, head, head_tree, applied_tree, prefix) {
        Ok(()) => original,
        Err(rollback_err) => Error::SubtreeRollbackFailed {
            operation,
            prefix: prefix.to_string(),
            original: Box::new(original),
            rollback_detail: rollback_err.to_string(),
        },
    }
}

fn gitmodules_text(
    operation: &'static str,
    prefix: &str,
    repo: &Repository,
    head_tree: &Tree<'_>,
) -> Result<Option<String>, Error> {
    let entry = match head_tree.get_path(Path::new(GITMODULES_FILE)) {
        Ok(entry) => entry,
        Err(err) if err.code() == ErrorCode::NotFound => return Ok(None),
        Err(err) => return Err(git_err(operation, err)),
    };
    if entry.filemode() == i32::from(FileMode::Link) {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::GitmodulesUnreadable));
    }
    let object = entry.to_object(repo).map_err(|err| git_err(operation, err))?;
    let Some(blob) = object.as_blob() else {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::GitmodulesUnreadable));
    };
    match std::str::from_utf8(blob.content()) {
        Ok(text) => Ok(Some(text.to_string())),
        Err(_) => Err(refused(operation, prefix, SubtreeMutationRefusal::GitmodulesUnreadable)),
    }
}

fn prefix_is_registered_submodule(text: &str, prefix: &str) -> bool {
    text.lines().any(|line| match line.trim().split_once('=') {
        Some((key, value)) => key.trim() == GITMODULES_PATH_KEY && value.trim() == prefix,
        None => false,
    })
}

fn require_prefix_not_submodule(
    operation: &'static str,
    prefix: &str,
    repo: &Repository,
    head_tree: &Tree<'_>,
) -> Result<(), Error> {
    let Some(text) = gitmodules_text(operation, prefix, repo, head_tree)? else {
        return Ok(());
    };
    if prefix_is_registered_submodule(&text, prefix) {
        return Err(refused(operation, prefix, SubtreeMutationRefusal::PrefixIsSubmodule));
    }
    Ok(())
}

fn grafted_tree(
    operation: &'static str,
    repo: &Repository,
    head_tree: &Tree<'_>,
    prefix_path: &Path,
    subtree_oid: Oid,
) -> Result<Oid, Error> {
    let mut updates = TreeUpdateBuilder::new();
    updates
        .upsert(prefix_path, subtree_oid, FileMode::Tree)
        .map_err(|err| git_err(operation, err))?;
    updates.create_updated(repo, head_tree).map_err(|err| git_err(operation, err))
}

fn checkout_scoped(
    operation: &'static str,
    repo: &Repository,
    baseline: &Tree<'_>,
    tree: &Tree<'_>,
    prefix: &str,
    recover: impl FnOnce(Error) -> Error,
) -> Result<(), Error> {
    let literal_prefix = literal_pathspec_segment(prefix);
    let mut checkout = CheckoutBuilder::new();
    checkout.safe().overwrite_ignored(false).baseline(baseline);
    checkout.path(literal_prefix.clone()).map_err(|err| git_err(operation, err))?;
    checkout
        .path(format!("{literal_prefix}{CHILD_GLOB_SUFFIX}"))
        .map_err(|err| git_err(operation, err))?;
    let mut conflicted = false;
    let written = guarded_checkout(repo, Some(tree.as_object()), None, &checkout)?.run(|| {
        repo.checkout_tree(tree.as_object(), Some(&mut checkout)).map_err(|err| {
            conflicted = err.code() == ErrorCode::Conflict;
            git_err(operation, err)
        })
    });
    written.map_err(|err| match err {
        _ if conflicted => refused(operation, prefix, SubtreeMutationRefusal::DirtyWorktree),
        Error::CheckoutFilterFailed { .. } | Error::CheckoutFilterPartial { .. } => err,
        _ => recover(err),
    })
}

fn literal_pathspec_segment(path: &str) -> String {
    let mut escaped = String::with_capacity(path.len());
    for (offset, character) in path.char_indices() {
        if matches!(character, '\\' | '*' | '?' | '[' | ']' | '!')
            || (offset == 0 && character == ':')
        {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    escaped
}

fn previous_subtree_entry(
    operation: &'static str,
    prefix: &str,
    repo_path: &str,
    repo: &Repository,
) -> Result<SubtreeEntry, Error> {
    let listing = crate::subtrees::list_subtrees(repo_path, || Ok(()))?;
    match listing.entries.into_iter().find(|entry| entry.prefix == prefix) {
        Some(entry) if listing.malformed_count == 0 => Ok(entry),
        Some(entry) => {
            let selected = crate::validation::parse_repository_oid(repo, &entry.last_sync_commit)
                .map_err(|err| git_err(operation, err))?;
            let mut walk = repo.revwalk().map_err(|err| git_err(operation, err))?;
            walk.set_sorting(Sort::TOPOLOGICAL).map_err(|err| git_err(operation, err))?;
            walk.push_head().map_err(|err| git_err(operation, err))?;
            for step in walk.take(super::MAX_SUBTREE_WALK_COMMITS) {
                let oid = step.map_err(|err| git_err(operation, err))?;
                if oid == selected {
                    return Ok(entry);
                }
                let commit = repo.find_commit(oid).map_err(|err| git_err(operation, err))?;
                if parse_subtree_trailers(&oid.to_string(), commit.message_bytes()).is_err() {
                    return Err(refused(
                        operation,
                        prefix,
                        SubtreeMutationRefusal::HistoryIncomplete,
                    ));
                }
            }
            Err(refused(operation, prefix, SubtreeMutationRefusal::HistoryIncomplete))
        }
        None if listing.complete => {
            Err(refused(operation, prefix, SubtreeMutationRefusal::NoPriorSubtree))
        }
        None => Err(refused(operation, prefix, SubtreeMutationRefusal::HistoryIncomplete)),
    }
}

fn resolve_previous_split_tree<'repo>(
    operation: &'static str,
    prefix: &str,
    repo: &'repo Repository,
    previous_split_oid: Oid,
) -> Result<Tree<'repo>, Error> {
    match repo.find_commit(previous_split_oid) {
        Ok(commit) => commit.tree().map_err(|err| git_err(operation, err)),
        Err(err) if err.code() == ErrorCode::NotFound => {
            Err(refused(operation, prefix, SubtreeMutationRefusal::SplitCommitMissing))
        }
        Err(err) => Err(git_err(operation, err)),
    }
}

#[cfg(test)]
#[path = "../../tests/unit/subtree_fetch.rs"]
mod fetch_tests;
