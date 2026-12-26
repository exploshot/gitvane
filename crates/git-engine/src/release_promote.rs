use git2::{ErrorCode, Oid, Repository};
use shared_errors::{Error, ReleaseRejection};
use shared_types::branch_integration::{
    BranchIntegrationOperation, BranchIntegrationOutcome, BranchIntegrationRequest,
};
use shared_types::release_flow::{
    PromoteBranchChange, PromoteBranchOutcome, PromoteBranchRequest, ReleasePushHook,
    ReleaseRefState,
};

use crate::branch_integration::{integrate_branches, list_branch_integration_sessions};
use crate::pre_push_hook::hook_installed;
use crate::ref_prefixes::{LOCAL_BRANCH_REF_PREFIX, REMOTE_BRANCH_REF_PREFIX};
use crate::repository::{git_err, open_repository};
use crate::{GitEnvironmentPolicy, StructuralPolicy};

const OPERATION: &str = "release_promote";
const PRE_PUSH_HOOK: &str = "pre-push";
const TAG_REF_PREFIX: &str = "refs/tags/";
const REFLOG_MESSAGE: &str = "release: promote";

fn fail(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

fn rejected(reason: ReleaseRejection) -> Error {
    Error::Release { reason }
}

fn optional(repo: &Repository, name: &str) -> Result<Option<Oid>, Error> {
    match repo.refname_to_id(name) {
        Ok(oid) => Ok(Some(oid)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(fail(error)),
    }
}

fn parsed(value: &str) -> Result<Oid, Error> {
    Oid::from_str(value).map_err(fail)
}

fn branch(reference: &str) -> Result<&str, Error> {
    reference
        .strip_prefix(LOCAL_BRANCH_REF_PREFIX)
        .filter(|_| git2::Reference::is_valid_name(reference))
        .ok_or_else(|| Error::Validation { reason: format!("'{reference}' is not a branch") })
}

pub fn release_refs(
    path: &str,
    remote: &str,
    names: &[String],
) -> Result<Vec<ReleaseRefState>, Error> {
    let repo = open_repository(path)?;
    names
        .iter()
        .map(|name| {
            let local = optional(&repo, name)?;
            let tracked = match name.strip_prefix(LOCAL_BRANCH_REF_PREFIX) {
                Some(short) => {
                    optional(&repo, &format!("{REMOTE_BRANCH_REF_PREFIX}{remote}/{short}"))?
                }
                None => None,
            };
            let mut state = ReleaseRefState {
                ref_name: name.clone(),
                local: local.map(|oid| oid.to_string()),
                remote: tracked.map(|oid| oid.to_string()),
                peeled: None,
                parents: Vec::new(),
                tree: None,
                tag_message: None,
            };
            if let Some(oid) = local {
                let object = repo.find_object(oid, None).map_err(fail)?;
                if name.starts_with(TAG_REF_PREFIX) {
                    state.tag_message = match object.as_tag() {
                        Some(tag) => tag
                            .message_bytes()
                            .map(|bytes| String::from_utf8_lossy(bytes).into_owned()),
                        None => None,
                    };
                }
                let commit = object.peel_to_commit().map_err(fail)?;
                state.peeled = Some(commit.id().to_string());
                state.parents = commit.parent_ids().map(|parent| parent.to_string()).collect();
                state.tree = Some(commit.tree_id().to_string());
            }
            Ok(state)
        })
        .collect()
}

pub fn release_push_hook(
    path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<Option<ReleasePushHook>, Error> {
    let repo = open_repository(path)?;
    Ok(hook_installed(&repo, environment, PRE_PUSH_HOOK)?.then_some(ReleasePushHook { lfs: None }))
}

fn move_branch(
    repo: &Repository,
    reference: &str,
    from: Option<Oid>,
    to: Oid,
) -> Result<(), Error> {
    let short = branch(reference)?;
    crate::ref_transaction::refuse_checked_out_branch(repo, short)?;
    let moved = || rejected(ReleaseRejection::Moved { ref_name: reference.to_owned() });
    match from {
        Some(current) if current == to => return Ok(()),
        Some(current) => {
            if !repo.graph_descendant_of(to, current).map_err(fail)? {
                return Err(moved());
            }
            repo.reference_matching(reference, to, true, current, REFLOG_MESSAGE)
        }
        None => repo.reference(reference, to, false, REFLOG_MESSAGE),
    }
    .map_err(|error| match error.code() {
        ErrorCode::Modified | ErrorCode::Locked | ErrorCode::Exists => moved(),
        _ => fail(error),
    })?;
    Ok(())
}

struct Merge<'request> {
    request: &'request PromoteBranchRequest,
    base: Oid,
    source: Oid,
    tree: Option<&'request str>,
}

fn merge(
    path: &str,
    repo: &Repository,
    current: Option<Oid>,
    merge: Merge<'_>,
    environment: GitEnvironmentPolicy,
) -> Result<PromoteBranchOutcome, Error> {
    let Merge { request, base, source, tree } = merge;
    let target = &request.target_ref;
    let target_name = branch(target)?;
    let source_name = branch(&request.source_ref)?;
    let ours = repo.find_commit(base).map_err(fail)?;
    let theirs = repo.find_commit(source).map_err(fail)?;
    let mut index = repo.merge_commits(&ours, &theirs, None).map_err(fail)?;
    if !index.has_conflicts() {
        let built = index.write_tree_to(repo).map_err(fail)?;
        if tree.is_some_and(|approved| approved != built.to_string()) {
            let branch = target_name.to_owned();
            return Err(rejected(ReleaseRejection::MergeChanged { branch }));
        }
        crate::ref_transaction::refuse_checked_out_branch(repo, target_name)?;
        let signature = repo.signature().map_err(fail)?;
        let message = format!("Merge branch '{source_name}' into {target_name}");
        let built = repo.find_tree(built).map_err(fail)?;
        let commit = repo
            .commit(None, &signature, &signature, &message, &built, &[&ours, &theirs])
            .map_err(fail)?;
        move_branch(repo, target, current, commit)?;
        return Ok(PromoteBranchOutcome::Moved {
            before: current.map(|oid| oid.to_string()),
            after: Some(commit.to_string()),
        });
    }
    if tree.is_some() {
        let branch = target_name.to_owned();
        return Err(rejected(ReleaseRejection::MergeChanged { branch }));
    }
    move_branch(repo, target, current, base)?;
    let source_tip = optional(repo, &request.source_ref)?;
    move_branch(repo, &request.source_ref, source_tip, source)?;
    let integration = BranchIntegrationRequest {
        source_ref: request.source_ref.clone(),
        target_ref: target.clone(),
        expected_source_oid: source.to_string(),
        expected_target_oid: base.to_string(),
        operation: BranchIntegrationOperation::Merge,
    };
    let outcome = integrate_branches(path, &integration, environment, StructuralPolicy::Disabled)?;
    Ok(match outcome {
        BranchIntegrationOutcome::Applied { result_oid, .. } => {
            PromoteBranchOutcome::Moved { before: Some(base.to_string()), after: Some(result_oid) }
        }
        BranchIntegrationOutcome::Conflicted { worktree_path, paths, .. } => {
            PromoteBranchOutcome::Conflicted {
                session: Box::new(integration),
                worktree_path,
                before: Some(base.to_string()),
                paths,
            }
        }
    })
}

pub fn promote_branch(
    path: &str,
    request: &PromoteBranchRequest,
    environment: GitEnvironmentPolicy,
) -> Result<PromoteBranchOutcome, Error> {
    let repo = open_repository(path)?;
    branch(&request.target_ref)?;
    let current = optional(&repo, &request.target_ref)?;
    if current.map(|oid| oid.to_string()) != request.expected_oid {
        let ref_name = request.target_ref.clone();
        return Err(rejected(ReleaseRejection::Moved { ref_name }));
    }
    let before = current.map(|oid| oid.to_string());
    match &request.change {
        PromoteBranchChange::FastForward { to } => {
            move_branch(&repo, &request.target_ref, current, parsed(to)?)?;
            Ok(PromoteBranchOutcome::Moved { before, after: Some(to.clone()) })
        }
        PromoteBranchChange::Merge { base, source, tree } => {
            let change = Merge {
                request,
                base: parsed(base)?,
                source: parsed(source)?,
                tree: tree.as_deref(),
            };
            merge(path, &repo, current, change, environment)
        }
        PromoteBranchChange::PutBack { to } => {
            let short = branch(&request.target_ref)?;
            crate::ref_transaction::refuse_checked_out_branch(&repo, short)?;
            let mut reference = repo.find_reference(&request.target_ref).map_err(fail)?;
            match to {
                Some(to) => {
                    reference.set_target(parsed(to)?, REFLOG_MESSAGE).map_err(fail)?;
                }
                None => reference.delete().map_err(fail)?,
            }
            Ok(PromoteBranchOutcome::Moved { before, after: to.clone() })
        }
    }
}

pub fn release_conflict_open(
    path: &str,
    request: &BranchIntegrationRequest,
) -> Result<bool, Error> {
    Ok(list_branch_integration_sessions(path)?.iter().any(|session| session.request == *request))
}
