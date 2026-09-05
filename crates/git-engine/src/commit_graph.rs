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
const REFERENCE_NAME_OPERATION: &str = "reference_name";
const REPOSITORY_ID_OPERATION: &str = "repository_id";
const HEAD_REF_NAME: &str = "HEAD";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitGraphSeedTip {
    name: String,
    target_oid: String,
}

impl CommitGraphSeedTip {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn target_oid(&self) -> &str {
        &self.target_oid
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitGraphRefSnapshot {
    repository_id: String,
    tips: Vec<CommitGraphSeedTip>,
}

impl CommitGraphRefSnapshot {
    pub fn repository_id(&self) -> &str {
        &self.repository_id
    }

    pub fn tips(&self) -> &[CommitGraphSeedTip] {
        &self.tips
    }
}

pub fn get_commit_graph(repo_path: &str) -> Result<Vec<CommitNode>, Error> {
    let snapshot = capture_commit_graph_refs(repo_path)?;
    get_commit_graph_from_snapshot(&snapshot)
}

pub fn get_commit_graph_from_snapshot(
    snapshot: &CommitGraphRefSnapshot,
) -> Result<Vec<CommitNode>, Error> {
    let repo = Repository::open(snapshot.repository_id())
        .map_err(|err| git_err(REPOSITORY_ID_OPERATION, err))?;

    let mut revwalk = repo.revwalk().map_err(|err| git_err("revwalk", err))?;
    revwalk
        .set_sorting(Sort::TOPOLOGICAL | Sort::TIME)
        .map_err(|err| git_err("revwalk_sort", err))?;

    let mut pushed = HashSet::new();
    for seed_tip in snapshot.tips() {
        let oid = Oid::from_str(seed_tip.target_oid())
            .map_err(|err| git_err(RESOLVE_REFERENCE_TIP_OPERATION, err))?;
        if pushed.insert(oid) {
            revwalk.push(oid).map_err(|err| git_err("revwalk_push", err))?;
        }
    }

    let mut nodes = Vec::new();
    for oid_result in revwalk.take(MAX_COMMIT_GRAPH_NODES) {
        let oid = oid_result.map_err(|err| git_err("revwalk_next", err))?;
        nodes.push(commit_node(&repo, oid)?);
    }
    Ok(nodes)
}

pub fn capture_commit_graph_refs(repo_path: &str) -> Result<CommitGraphRefSnapshot, Error> {
    let repo = open_repository(repo_path)?;
    let repository_id = repo.path().to_str().map(str::to_string).ok_or_else(|| Error::Git {
        operation: REPOSITORY_ID_OPERATION,
        detail: "repository path is not UTF-8".to_string(),
    })?;
    let tips = collect_seed_tips(&repo)?
        .into_iter()
        .map(|seed_tip| CommitGraphSeedTip {
            name: seed_tip.name,
            target_oid: seed_tip.target_oid.to_string(),
        })
        .collect();

    Ok(CommitGraphRefSnapshot { repository_id, tips })
}

struct SeedTip {
    name: String,
    target_oid: Oid,
}

fn collect_seed_tips(repo: &Repository) -> Result<Vec<SeedTip>, Error> {
    let mut seed_tips = Vec::new();
    collect_repository_head_seed(repo, HEAD_REF_NAME, &mut seed_tips, "head")?;

    let references = repo.references().map_err(|err| git_err("references", err))?;
    for reference_result in references {
        let reference = reference_result.map_err(|err| git_err("reference", err))?;
        if reference.is_branch() || reference.is_remote() || reference.is_tag() {
            let name = reference.name().ok_or_else(|| Error::Git {
                operation: REFERENCE_NAME_OPERATION,
                detail: "reference name is not UTF-8".to_string(),
            })?;
            collect_reference_seed(&reference, name, &mut seed_tips)?;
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
        let seed_name = format!("worktree:{worktree_name}:{HEAD_REF_NAME}");
        collect_repository_head_seed(
            &worktree_repo,
            &seed_name,
            &mut seed_tips,
            WORKTREE_HEAD_OPERATION,
        )?;
    }

    seed_tips.sort_unstable_by(|left, right| {
        (&left.name, left.target_oid).cmp(&(&right.name, right.target_oid))
    });
    Ok(seed_tips)
}

fn collect_repository_head_seed(
    repo: &Repository,
    seed_name: &str,
    seed_tips: &mut Vec<SeedTip>,
    operation: &'static str,
) -> Result<(), Error> {
    match repo.head() {
        Ok(head) => collect_reference_seed(&head, seed_name, seed_tips),
        Err(err) if err.code() == git2::ErrorCode::UnbornBranch => Ok(()),
        Err(err) => Err(git_err(operation, err)),
    }
}

fn collect_reference_seed(
    reference: &git2::Reference<'_>,
    name: &str,
    seed_tips: &mut Vec<SeedTip>,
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
    seed_tips.push(SeedTip { name: name.to_string(), target_oid: oid });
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
