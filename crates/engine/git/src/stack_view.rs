use git2::{BranchType, ErrorCode, Repository, Sort};
use shared_errors::Error;
use shared_types::{Stack, StackBranchCommit, StackBranchSummary, StackBranchUnavailable};

use crate::repository::{git_err, open_repository};
use crate::stack_graph::STACK_MAX_NODES;
use crate::validation::local_branch_name_is_valid;

const OPERATION: &str = "read_stack_branch_summaries";
const INVALID_STACK: &str = "stack branch list exceeds the supported size";
const INVALID_BRANCH: &str = "stack contains an invalid branch name";
const INVALID_PARENT: &str = "stack branch has no primary parent";
const COUNT_OVERFLOW: &str = "stack branch counts exceed the supported range";
pub const STACK_VIEW_COMMIT_LIMIT: usize = 40;

fn branch_tip(repository: &Repository, name: &str) -> Result<Option<git2::Oid>, Error> {
    if !local_branch_name_is_valid(name).map_err(|error| git_err(OPERATION, error))? {
        return Err(Error::Validation { reason: INVALID_BRANCH.to_string() });
    }
    match repository.find_branch(name, BranchType::Local) {
        Ok(branch) => Ok(branch.get().target()),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn count(value: usize) -> Result<u32, Error> {
    u32::try_from(value).map_err(|_| Error::Validation { reason: COUNT_OVERFLOW.to_string() })
}

pub fn read_stack_branch_summaries(
    repo_path: &str,
    stack: &Stack,
) -> Result<Vec<StackBranchSummary>, Error> {
    if stack.nodes.len() > STACK_MAX_NODES {
        return Err(Error::Validation { reason: INVALID_STACK.to_string() });
    }
    let repository = open_repository(repo_path)?;
    let checked_out = match repository.head() {
        _ if crate::own_head::is_borrowed(&repository) => crate::own_head::own_branch(&repository)?,
        Ok(head) => Some(head.shorthand().map_err(|error| git_err(OPERATION, error))?.to_string()),
        Err(error) if matches!(error.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => None,
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    stack
        .nodes
        .iter()
        .map(|node| {
            let parent = stack
                .edges
                .iter()
                .find(|edge| edge.primary && edge.child_branch == node.branch_name)
                .ok_or_else(|| Error::Validation { reason: INVALID_PARENT.to_string() })?;
            let tip = branch_tip(&repository, &node.branch_name)?;
            let parent_tip = branch_tip(&repository, &parent.parent_branch)?;
            let mut row = StackBranchSummary {
                branch_name: node.branch_name.clone(),
                parent_branch: parent.parent_branch.clone(),
                parent_tip_oid: parent_tip.map(|oid| oid.to_string()),
                base_oid: None,
                tip_oid: tip.map(|oid| oid.to_string()),
                ahead: 0,
                behind: 0,
                files_changed: 0,
                additions: 0,
                deletions: 0,
                commits: Vec::new(),
                commits_truncated: false,
                checked_out: checked_out.as_deref() == Some(node.branch_name.as_str()),
                can_adopt_tip: false,
                pull_request: None,
                unavailable: None,
            };
            let Some(tip) = tip else {
                row.unavailable = Some(StackBranchUnavailable::MissingBranch);
                return Ok(row);
            };
            let Some(parent_tip) = parent_tip else {
                row.unavailable = Some(StackBranchUnavailable::MissingParent);
                return Ok(row);
            };
            let stored_tip = crate::validation::parse_repository_oid(&repository, &node.tip_oid)
                .map_err(|error| git_err(OPERATION, error))?;
            if tip != stored_tip {
                match repository.find_commit(stored_tip) {
                    Ok(_) => {
                        let (_, behind_stored) = repository
                            .graph_ahead_behind(tip, stored_tip)
                            .map_err(|error| git_err(OPERATION, error))?;
                        row.can_adopt_tip = behind_stored == 0;
                    }
                    Err(error) if error.code() == ErrorCode::NotFound => {}
                    Err(error) => return Err(git_err(OPERATION, error)),
                }
            }
            let (ahead, behind) = repository
                .graph_ahead_behind(tip, parent_tip)
                .map_err(|error| git_err(OPERATION, error))?;
            row.ahead = count(ahead)?;
            row.behind = count(behind)?;
            let base = match repository.merge_base(tip, parent_tip) {
                Ok(base) => base,
                Err(error) if error.code() == ErrorCode::NotFound => {
                    row.can_adopt_tip = false;
                    row.unavailable = Some(StackBranchUnavailable::NoCommonAncestor);
                    return Ok(row);
                }
                Err(error) => return Err(git_err(OPERATION, error)),
            };
            row.base_oid = Some(base.to_string());
            let base_tree = repository
                .find_commit(base)
                .map_err(|error| git_err(OPERATION, error))?
                .tree()
                .map_err(|error| git_err(OPERATION, error))?;
            let tip_tree = repository
                .find_commit(tip)
                .map_err(|error| git_err(OPERATION, error))?
                .tree()
                .map_err(|error| git_err(OPERATION, error))?;
            let diff = repository
                .diff_tree_to_tree(Some(&base_tree), Some(&tip_tree), None)
                .map_err(|error| git_err(OPERATION, error))?;
            let stats = diff.stats().map_err(|error| git_err(OPERATION, error))?;
            row.files_changed = count(stats.files_changed())?;
            row.additions = u64::try_from(stats.insertions())
                .map_err(|_| Error::Validation { reason: COUNT_OVERFLOW.to_string() })?;
            row.deletions = u64::try_from(stats.deletions())
                .map_err(|_| Error::Validation { reason: COUNT_OVERFLOW.to_string() })?;
            let mut walk = repository.revwalk().map_err(|error| git_err(OPERATION, error))?;
            walk.set_sorting(Sort::TOPOLOGICAL | Sort::TIME)
                .map_err(|error| git_err(OPERATION, error))?;
            walk.push(tip).map_err(|error| git_err(OPERATION, error))?;
            walk.hide(base).map_err(|error| git_err(OPERATION, error))?;
            for oid in walk.take(STACK_VIEW_COMMIT_LIMIT + 1) {
                if row.commits.len() == STACK_VIEW_COMMIT_LIMIT {
                    row.commits_truncated = true;
                    break;
                }
                let oid = oid.map_err(|error| git_err(OPERATION, error))?;
                let commit =
                    repository.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
                let message = String::from_utf8_lossy(commit.message_bytes());
                let subject = match message.lines().next() {
                    Some(subject) => subject.to_string(),
                    None => String::new(),
                };
                row.commits.push(StackBranchCommit {
                    oid: oid.to_string(),
                    subject,
                    agent_run: None,
                });
            }
            Ok(row)
        })
        .collect()
}
