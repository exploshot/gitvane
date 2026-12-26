use git2::{BranchType, Commit, Oid, Repository};
use shared_errors::Error;

use crate::checkout::create_branch_at_revision;
use crate::repository::git_err;
use crate::stack_graph::validated_branch_name;
use crate::stack_repository::{STACK_ANCESTRY_MAX_COMMITS, StackRepository};
use crate::stack_restack::{commit_like, conflicted_paths};
use crate::validation::validated_oid;

const OPERATION: &str = "stack_plan";
const NON_MERGE_MAINLINE: u32 = 0;
const ROOT_PARENT_COUNT: usize = 0;
const SINGLE_PARENT: usize = 1;
const EXISTING_BRANCH_UNRELATED: &str = "existing branch shares no history with the layer below";
const MERGE_COMMIT_REFUSED: &str = "merge commits cannot be picked into a stack layer";
const ROOT_COMMIT_REFUSED: &str = "root commits cannot be picked into a stack layer";
const EXISTING_BRANCH_NOT_AHEAD: &str = "existing branch has no commits above the layer below";
const EMPTY_COMMIT_LIST: &str = "layer has no commits to pick";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StackPlanSource {
    Existing { branch: String },
    Commits { branch_name: String, oids: Vec<String> },
    Empty { branch_name: String },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaterializedStackBranch {
    pub branch_name: String,
    pub fork_oid: String,
    pub tip_oid: String,
    pub created: bool,
}

struct ResolvedLayer {
    branch_name: String,
    fork: Oid,
    tip: Oid,
    created: bool,
}

pub fn materialize_stack_plan(
    repo_path: &str,
    trunk_branch: &str,
    layers: &[StackPlanSource],
) -> Result<Vec<MaterializedStackBranch>, Error> {
    let stack_repository = StackRepository::open(repo_path, STACK_ANCESTRY_MAX_COMMITS)?;
    let repository = stack_repository.git_repository();
    let mut base = validated_oid(&stack_repository.branch_tip(trunk_branch)?)?;
    let mut resolved = Vec::with_capacity(layers.len());
    for layer in layers {
        let next = resolve_layer(&stack_repository, repository, base, layer)?;
        base = next.tip;
        resolved.push(next);
    }
    let mut picked: Vec<&mut Oid> = resolved
        .iter_mut()
        .filter(|layer| layer.created)
        .flat_map(|layer| [&mut layer.fork, &mut layer.tip])
        .collect();
    let environment = crate::GitEnvironmentPolicy::ScrubInherited;
    crate::commit_writer::sign_rewritten(repository, environment, &mut picked)?;
    create_missing_branches(repo_path, repository, &resolved)?;
    Ok(resolved
        .into_iter()
        .map(|layer| MaterializedStackBranch {
            branch_name: layer.branch_name,
            fork_oid: layer.fork.to_string(),
            tip_oid: layer.tip.to_string(),
            created: layer.created,
        })
        .collect())
}

fn resolve_layer(
    stack_repository: &StackRepository,
    repository: &Repository,
    base: Oid,
    layer: &StackPlanSource,
) -> Result<ResolvedLayer, Error> {
    match layer {
        StackPlanSource::Existing { branch } => {
            let tip = validated_oid(&stack_repository.branch_tip(branch)?)?;
            let fork = stack_repository
                .merge_base(&base.to_string(), &tip.to_string())?
                .ok_or_else(|| Error::BranchMutationRefused {
                    branch_name: branch.clone(),
                    detail: EXISTING_BRANCH_UNRELATED.to_string(),
                })?;
            let fork = validated_oid(&fork)?;
            if fork == tip {
                return Err(refusal(branch, EXISTING_BRANCH_NOT_AHEAD.to_string()));
            }
            Ok(ResolvedLayer { branch_name: branch.clone(), fork, tip, created: false })
        }
        StackPlanSource::Commits { branch_name, oids } => {
            validated_branch_name(branch_name)?;
            let tip = pick_commits(repository, branch_name, base, oids)?;
            Ok(ResolvedLayer { branch_name: branch_name.clone(), fork: base, tip, created: true })
        }
        StackPlanSource::Empty { branch_name } => {
            validated_branch_name(branch_name)?;
            Ok(ResolvedLayer {
                branch_name: branch_name.clone(),
                fork: base,
                tip: base,
                created: true,
            })
        }
    }
}

fn pick_commits(
    repository: &Repository,
    branch_name: &str,
    base: Oid,
    oids: &[String],
) -> Result<Oid, Error> {
    if oids.is_empty() {
        return Err(refusal(branch_name, EMPTY_COMMIT_LIST.to_string()));
    }
    let mut tip = base;
    for oid in oids {
        let picked =
            repository.find_commit(validated_oid(oid)?).map_err(|err| git_err(OPERATION, err))?;
        match picked.parent_count() {
            ROOT_PARENT_COUNT => {
                return Err(refusal(branch_name, format!("{ROOT_COMMIT_REFUSED}: {oid}")));
            }
            SINGLE_PARENT => {}
            _ => return Err(refusal(branch_name, format!("{MERGE_COMMIT_REFUSED}: {oid}"))),
        }
        tip = pick_onto(repository, branch_name, &picked, tip)?;
    }
    Ok(tip)
}

fn pick_onto(
    repository: &Repository,
    branch_name: &str,
    picked: &Commit<'_>,
    onto: Oid,
) -> Result<Oid, Error> {
    let onto_commit = repository.find_commit(onto).map_err(|err| git_err(OPERATION, err))?;
    let mut index = repository
        .cherrypick_commit(picked, &onto_commit, NON_MERGE_MAINLINE, None)
        .map_err(|err| git_err(OPERATION, err))?;
    if index.has_conflicts() {
        let paths = conflicted_paths(&index)?.join(", ");
        return Err(refusal(branch_name, format!("commit {} conflicts in {paths}", picked.id())));
    }
    let tree = index.write_tree_to(repository).map_err(|err| git_err(OPERATION, err))?;
    if tree == onto_commit.tree_id() {
        return Err(refusal(branch_name, format!("commit {} is already applied", picked.id())));
    }
    commit_like(repository, picked, tree, &onto_commit)
}

fn create_missing_branches(
    repo_path: &str,
    repository: &Repository,
    resolved: &[ResolvedLayer],
) -> Result<(), Error> {
    let mut created: Vec<&str> = Vec::new();
    for layer in resolved.iter().filter(|layer| layer.created) {
        let outcome = create_branch_at_revision(
            repo_path,
            repository,
            &layer.branch_name,
            &layer.tip.to_string(),
            false,
            crate::GitEnvironmentPolicy::ScrubInherited,
        );
        if let Err(error) = outcome {
            return Err(crate::worktrees::with_rollback(
                error,
                delete_created_branches(repository, &created),
            ));
        }
        created.push(&layer.branch_name);
    }
    Ok(())
}

fn delete_created_branches(repository: &Repository, created: &[&str]) -> Result<(), Error> {
    let mut result = Ok(());
    for name in created {
        let cleanup = repository
            .find_branch(name, BranchType::Local)
            .map_err(|error| git_err(OPERATION, error))
            .and_then(|branch| {
                crate::ref_transaction::delete_branch(
                    repository,
                    &branch,
                    crate::GitEnvironmentPolicy::ScrubInherited,
                )
            });
        result = match result {
            Ok(()) => cleanup,
            Err(error) => Err(crate::worktrees::with_rollback(error, cleanup)),
        };
    }
    result
}

fn refusal(branch_name: &str, detail: String) -> Error {
    Error::BranchMutationRefused { branch_name: branch_name.to_string(), detail }
}
