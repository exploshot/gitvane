use std::collections::HashSet;

use git2::{ObjectType, Oid, Repository, Sort};
use shared_errors::Error;
use shared_types::{CommitNode, Signature};

use crate::repository::{git_err, open_repository};

const MAX_COMMIT_GRAPH_NODES: usize = 5_000;
const RESOLVE_REFERENCE_TIP_OPERATION: &str = "resolve_ref_tip";
const PEEL_REFERENCE_OBJECT_OPERATION: &str = "peel_ref_object";
const REFERENCE_OBJECT_KIND_OPERATION: &str = "reference_object_kind";

pub fn get_commit_graph(repo_path: &str) -> Result<Vec<CommitNode>, Error> {
    let repo = open_repository(repo_path)?;

    let mut revwalk = repo.revwalk().map_err(|err| git_err("revwalk", err))?;
    revwalk
        .set_sorting(Sort::TOPOLOGICAL | Sort::TIME)
        .map_err(|err| git_err("revwalk_sort", err))?;

    let mut pushed = HashSet::new();
    match repo.head() {
        Ok(head) => push_reference_tip(&mut revwalk, &head, &mut pushed)?,
        Err(err) if err.code() == git2::ErrorCode::UnbornBranch => {}
        Err(err) => return Err(git_err("head", err)),
    }

    let references = repo.references().map_err(|err| git_err("references", err))?;
    for reference_result in references {
        let reference = reference_result.map_err(|err| git_err("reference", err))?;
        if reference.is_branch() || reference.is_remote() || reference.is_tag() {
            push_reference_tip(&mut revwalk, &reference, &mut pushed)?;
        }
    }

    let mut nodes = Vec::new();
    for oid_result in revwalk.take(MAX_COMMIT_GRAPH_NODES) {
        let oid = oid_result.map_err(|err| git_err("revwalk_next", err))?;
        nodes.push(commit_node(&repo, oid)?);
    }
    Ok(nodes)
}

fn push_reference_tip(
    revwalk: &mut git2::Revwalk<'_>,
    reference: &git2::Reference<'_>,
    pushed: &mut HashSet<Oid>,
) -> Result<(), Error> {
    let referenced_object = reference
        .peel(ObjectType::Any)
        .map_err(|err| git_err(RESOLVE_REFERENCE_TIP_OPERATION, err))?;
    let peeled_object = referenced_object
        .peel(ObjectType::Any)
        .map_err(|err| git_err(PEEL_REFERENCE_OBJECT_OPERATION, err))?;
    let oid = match peeled_object.kind() {
        Some(ObjectType::Commit) => peeled_object.id(),
        Some(ObjectType::Blob | ObjectType::Tree) => return Ok(()),
        Some(ObjectType::Any | ObjectType::Tag) | None => {
            return Err(Error::Git {
                operation: REFERENCE_OBJECT_KIND_OPERATION,
                detail: format!(
                    "reference {:?} resolved to unsupported object kind {:?}",
                    reference.name(),
                    peeled_object.kind()
                ),
            });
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
    let author = signature(&commit.author());
    let committer = signature(&commit.committer());

    let summary = match commit.summary() {
        Some(s) => s.to_string(),
        None => String::new(),
    };
    let body = commit.body().map(|b| b.to_string());

    Ok(CommitNode { sha: oid.to_string(), parents, author, committer, summary, body })
}

fn signature(sig: &git2::Signature) -> Signature {
    let name = match sig.name() {
        Some(n) => n.to_string(),
        None => String::new(),
    };
    let email = match sig.email() {
        Some(e) => e.to_string(),
        None => String::new(),
    };
    let when = sig.when();

    Signature { name, email, timestamp: when.seconds(), offset_minutes: when.offset_minutes() }
}
