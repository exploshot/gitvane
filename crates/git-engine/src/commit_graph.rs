use std::collections::HashSet;

use git2::{ObjectType, Oid, Repository, Sort};
use shared_errors::Error;
use shared_types::{CommitNode, Signature};

use crate::repository::{git_err, open_repository};

const MAX_COMMIT_GRAPH_NODES: usize = 5_000;
const FIND_WORKTREE_OPERATION: &str = "find_worktree";
const LIST_WORKTREES_OPERATION: &str = "list_worktrees";
const RESOLVE_REFERENCE_TIP_OPERATION: &str = "resolve_ref_tip";
const COMMIT_METADATA_OPERATION: &str = "commit_metadata";
const COMMIT_SIGNATURE_EMAIL_FIELD: &str = "signature email";
const COMMIT_SIGNATURE_NAME_FIELD: &str = "signature name";
const COMMIT_SUMMARY_FIELD: &str = "summary";
const WORKTREE_HEAD_OPERATION: &str = "worktree_head";
const WORKTREE_NAME_OPERATION: &str = "worktree_name";
const WORKTREE_OPEN_OPERATION: &str = "open_worktree";

pub fn get_commit_graph(repo_path: &str) -> Result<Vec<CommitNode>, Error> {
    let repo = open_repository(repo_path)?;

    let mut revwalk = repo.revwalk().map_err(|err| git_err("revwalk", err))?;
    revwalk
        .set_sorting(Sort::TOPOLOGICAL | Sort::TIME)
        .map_err(|err| git_err("revwalk_sort", err))?;

    let mut pushed = HashSet::new();
    push_repository_head(&mut revwalk, &repo, &mut pushed, "head")?;

    let references = repo.references().map_err(|err| git_err("references", err))?;
    for reference_result in references {
        let reference = reference_result.map_err(|err| git_err("reference", err))?;
        if reference.is_branch() || reference.is_remote() || reference.is_tag() {
            push_reference_tip(&mut revwalk, &reference, &mut pushed)?;
        }
    }

    let worktree_names = repo.worktrees().map_err(|err| git_err(LIST_WORKTREES_OPERATION, err))?;
    for worktree_name in worktree_names.iter() {
        let worktree_name = worktree_name.ok_or_else(|| Error::Git {
            operation: WORKTREE_NAME_OPERATION,
            detail: "worktree name is not UTF-8".to_string(),
        })?;
        let worktree = repo
            .find_worktree(worktree_name)
            .map_err(|err| git_err(FIND_WORKTREE_OPERATION, err))?;
        let worktree_repo = Repository::open_from_worktree(&worktree)
            .map_err(|err| git_err(WORKTREE_OPEN_OPERATION, err))?;
        push_repository_head(&mut revwalk, &worktree_repo, &mut pushed, WORKTREE_HEAD_OPERATION)?;
    }

    let mut nodes = Vec::new();
    for oid_result in revwalk.take(MAX_COMMIT_GRAPH_NODES) {
        let oid = oid_result.map_err(|err| git_err("revwalk_next", err))?;
        nodes.push(commit_node(&repo, oid)?);
    }
    Ok(nodes)
}

fn push_repository_head(
    revwalk: &mut git2::Revwalk<'_>,
    repo: &Repository,
    pushed: &mut HashSet<Oid>,
    operation: &'static str,
) -> Result<(), Error> {
    match repo.head() {
        Ok(head) => push_reference_tip(revwalk, &head, pushed),
        Err(err) if err.code() == git2::ErrorCode::UnbornBranch => Ok(()),
        Err(err) => Err(git_err(operation, err)),
    }
}

fn push_reference_tip(
    revwalk: &mut git2::Revwalk<'_>,
    reference: &git2::Reference<'_>,
    pushed: &mut HashSet<Oid>,
) -> Result<(), Error> {
    let peeled_object = reference
        .peel(ObjectType::Any)
        .map_err(|err| git_err(RESOLVE_REFERENCE_TIP_OPERATION, err))?;
    let oid = match peeled_object.kind() {
        Some(ObjectType::Commit) => peeled_object.id(),
        Some(ObjectType::Any | ObjectType::Blob | ObjectType::Tag | ObjectType::Tree) | None => {
            return Ok(())
        }
    };

    if pushed.insert(oid) {
        revwalk.push(oid).map_err(|err| git_err("revwalk_push", err))?;
    }

    Ok(())
}

fn commit_node(repo: &Repository, oid: Oid) -> Result<CommitNode, Error> {
    let commit = repo.find_commit(oid).map_err(|err| git_err("find_commit", err))?;

    let parents = commit.parent_ids().map(|id| id.to_string()).collect();
    let author = signature(&commit.author())?;
    let committer = signature(&commit.committer())?;

    let summary = required_commit_metadata(commit.summary(), COMMIT_SUMMARY_FIELD)?;
    let body = commit.body().map(|b| b.to_string());

    Ok(CommitNode { sha: oid.to_string(), parents, author, committer, summary, body })
}

fn signature(sig: &git2::Signature) -> Result<Signature, Error> {
    let name = required_commit_metadata(sig.name(), COMMIT_SIGNATURE_NAME_FIELD)?;
    let email = required_commit_metadata(sig.email(), COMMIT_SIGNATURE_EMAIL_FIELD)?;
    let when = sig.when();

    Ok(Signature { name, email, timestamp: when.seconds(), offset_minutes: when.offset_minutes() })
}

fn required_commit_metadata(value: Option<&str>, field: &'static str) -> Result<String, Error> {
    value.map(str::to_string).ok_or_else(|| Error::Git {
        operation: COMMIT_METADATA_OPERATION,
        detail: format!("commit {field} is missing"),
    })
}
