use git2::{Oid, Repository, Sort};
use shared_errors::Error;
use shared_types::{CommitNode, Signature};

use crate::repository::{git_err, open_repository};

const MAX_COMMIT_GRAPH_NODES: usize = 5_000;

pub fn get_commit_graph(repo_path: &str) -> Result<Vec<CommitNode>, Error> {
    let repo = open_repository(repo_path)?;

    let mut revwalk = repo.revwalk().map_err(|err| git_err("revwalk", err))?;
    revwalk
        .set_sorting(Sort::TOPOLOGICAL | Sort::TIME)
        .map_err(|err| git_err("revwalk_sort", err))?;

    match revwalk.push_head() {
        Ok(()) => {}
        Err(err) if err.code() == git2::ErrorCode::UnbornBranch => return Ok(Vec::new()),
        Err(err) => return Err(git_err("revwalk_push_head", err)),
    }

    let mut nodes = Vec::new();
    for oid_result in revwalk.take(MAX_COMMIT_GRAPH_NODES) {
        let oid = oid_result.map_err(|err| git_err("revwalk_next", err))?;
        nodes.push(commit_node(&repo, oid)?);
    }
    Ok(nodes)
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
