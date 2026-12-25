use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::Arc;

use shared_errors::{Error, Result, StackRejection};
use shared_types::{
    BranchDeleteRequest, BranchRef, RefKind, STACK_SCHEMA_VERSION, Stack, StackEdge, StackId,
    StackNode, StackProvenance,
};

use crate::stack_commands::{
    StackJobContext, StackServices, create_stack_impl, path_to_utf8_owned, stacks_for_repository,
};

pub const STACK_NAME_MAX_CHARS: usize = 128;
const LAYER_BRANCH_MISSING: &str = "Choose or enter a branch name";
const LAYER_BRANCH_INVALID: &str = "This is not a valid branch name";
const LAYER_BRANCH_DUPLICATE: &str = "Another layer in this plan uses this branch";
const LAYER_BRANCH_EXISTS: &str = "A branch with this name already exists";
const LAYER_BRANCH_GONE: &str = "This branch no longer exists";
const LAYER_BRANCH_IN_STACK: &str = "This branch already belongs to another stack";
const LAYER_COMMITS_MISSING: &str = "Pick at least one commit";
const INVALID_STACK_NAME: &str = "stack name must be nonempty, within the length limit, \
     and contain no controls";
const ROLLBACK_FAILED: &str = "rolling back the created branches failed";
const PLAN_DRAFT_KEPT: &str = "a stack plan draft already exists without this branch; \
     add the branch there or discard the draft";
const NO_PLAN_DRAFT: &str = "there is no stack plan draft for this repository";
const SEED_NOT_OWN_BRANCH: &str = "a stack starts only from a branch of this repository; \
     this pull request comes from a fork or names no branch";
const SEED_TIP_DIFFERS: &str = "the local branch is missing or is not at the head commit \
     of the pull request; check out the pull request first";

pub fn create_stack_from_plan_impl(
    services: &StackServices,
    store: Arc<store::SqlStore>,
    canonical: PathBuf,
    job_context: &dyn StackJobContext,
) -> Result<Stack> {
    let repo_path = path_to_utf8_owned(&canonical)?;
    let identity = path_to_utf8_owned(&git_engine::repository_identity(&repo_path)?)?;
    let draft = store::load_stack_plan_draft(&store, &identity)?
        .ok_or_else(|| Error::Validation { reason: NO_PLAN_DRAFT.to_string() })?;
    let display_name = validated_display_name(&draft.display_name)?;
    let trunk =
        git_engine::StackRepository::open(&repo_path, git_engine::STACK_ANCESTRY_MAX_COMMITS)?
            .default_trunk_branch()?;
    let stack_id = StackId::new(store::RecordId::generate()?.as_str().to_string());
    reject_owned_branches(services, &store, &identity, &draft)?;
    let sources: Vec<git_engine::StackPlanSource> = draft.layers.iter().map(plan_source).collect();
    let materialized = git_engine::materialize_stack_plan(&repo_path, &trunk, &sources)?;
    let titles = layer_titles(&draft);
    let stack = plan_stack(stack_id, identity.clone(), display_name, &trunk, &materialized);
    let persisted = persist_plan(
        services,
        &store,
        &PlanCreation { identity: &identity, repo_path: &repo_path, titles: &titles },
        stack,
        canonical,
        job_context,
    );
    persisted.map_err(|error| {
        match roll_back(&store, &identity, &repo_path, &draft, &materialized, &titles) {
            Ok(()) => error,
            Err(rollback) => rollback_failure(&materialized, &error, &rollback),
        }
    })
}

struct PlanCreation<'a> {
    identity: &'a str,
    repo_path: &'a str,
    titles: &'a [(String, String)],
}

fn persist_plan(
    services: &StackServices,
    store: &Arc<store::SqlStore>,
    creation: &PlanCreation<'_>,
    stack: Stack,
    canonical: PathBuf,
    job_context: &dyn StackJobContext,
) -> Result<Stack> {
    store::save_stack_plan_titles(store, creation.identity, creation.titles)?;
    store::discard_stack_plan_draft(store, creation.identity)?;
    create_stack_impl(
        services,
        Arc::clone(store),
        creation.repo_path.to_string(),
        stack,
        canonical,
        job_context,
    )
}

fn rollback_failure(
    materialized: &[git_engine::MaterializedStackBranch],
    original: &Error,
    rollback: &Error,
) -> Error {
    Error::BranchMutationRefused {
        branch_name: materialized
            .iter()
            .map(|branch| branch.branch_name.as_str())
            .collect::<Vec<_>>()
            .join(", "),
        detail: format!("{original}; {ROLLBACK_FAILED}: {rollback}"),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackNameFault {
    Missing,
    TooLong,
    Controls,
}

impl StackNameFault {
    pub fn message(self) -> &'static str {
        match self {
            Self::Missing => "Enter a stack name",
            Self::TooLong => "Use a shorter name",
            Self::Controls => "Remove control characters from the name",
        }
    }
}

pub fn stack_name_fault(display_name: &str) -> Option<StackNameFault> {
    match display_name.trim() {
        "" => Some(StackNameFault::Missing),
        name if name.chars().count() > STACK_NAME_MAX_CHARS => Some(StackNameFault::TooLong),
        _ if display_name.chars().any(char::is_control) => Some(StackNameFault::Controls),
        _ => None,
    }
}

fn validated_display_name(display_name: &str) -> Result<String> {
    if stack_name_fault(display_name).is_some() {
        return Err(Error::Validation { reason: INVALID_STACK_NAME.to_string() });
    }
    Ok(display_name.trim().to_string())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanSeed {
    pub branch: String,
    pub title: String,
    pub head_oid: String,
}

impl PlanSeed {
    pub fn of_pull_request(
        branch: Option<&str>,
        from_fork: bool,
        title: &str,
        head_oid: &str,
    ) -> Result<Self> {
        let branch = branch
            .filter(|_| !from_fork)
            .ok_or_else(|| Error::Validation { reason: SEED_NOT_OWN_BRANCH.to_string() })?;
        Ok(Self {
            branch: branch.to_string(),
            title: title.to_string(),
            head_oid: head_oid.to_string(),
        })
    }
}

pub fn seeded_draft(
    current: Option<store::StackPlanDraft>,
    seed: &PlanSeed,
    local_tip: Option<&str>,
) -> Result<store::StackPlanDraft> {
    if local_tip != Some(seed.head_oid.as_str()) {
        return Err(Error::Validation { reason: SEED_TIP_DIFFERS.to_string() });
    }
    let (branch, title) = (seed.branch.as_str(), seed.title.as_str());
    match current {
        None => Ok(store::StackPlanDraft {
            display_name: title.trim().chars().take(STACK_NAME_MAX_CHARS).collect(),
            layers: vec![store::StackPlanLayer {
                id: 1,
                branch_name: String::new(),
                title: title.trim().to_string(),
                source: store::StackPlanLayerSource::Existing { branch: branch.to_string() },
            }],
        }),
        Some(draft) if draft.layers.iter().any(|layer| layer_branch(layer) == branch) => Ok(draft),
        Some(_) => Err(Error::Validation { reason: PLAN_DRAFT_KEPT.to_string() }),
    }
}

pub fn layer_branch(layer: &store::StackPlanLayer) -> &str {
    match &layer.source {
        store::StackPlanLayerSource::Existing { branch } => branch,
        store::StackPlanLayerSource::Commits { .. } | store::StackPlanLayerSource::Empty => {
            &layer.branch_name
        }
    }
}

pub fn layer_bases<'a>(trunk: &'a str, layers: &'a [store::StackPlanLayer]) -> Vec<&'a str> {
    std::iter::once(trunk).chain(layers.iter().map(layer_branch)).take(layers.len()).collect()
}

pub fn owned_branches(stacks: &[Stack]) -> BTreeSet<&str> {
    stacks
        .iter()
        .flat_map(|stack| stack.nodes.iter())
        .map(|node| node.branch_name.as_str())
        .collect()
}

pub fn local_branch_names(refs: &[BranchRef]) -> Vec<&str> {
    refs.iter()
        .filter(|branch| matches!(branch.kind, RefKind::LocalBranch))
        .map(|branch| branch.name.as_str())
        .collect()
}

pub fn layer_faults(
    layers: &[store::StackPlanLayer],
    branches: &[&str],
    owned: &BTreeSet<&str>,
) -> Vec<Option<&'static str>> {
    let fault = |position: usize, layer: &store::StackPlanLayer| {
        let branch = layer_branch(layer);
        if branch.is_empty() {
            return Some(LAYER_BRANCH_MISSING);
        }
        let existing = matches!(layer.source, store::StackPlanLayerSource::Existing { .. });
        let known = branches.contains(&branch);
        let duplicate = layers
            .iter()
            .enumerate()
            .any(|(other, candidate)| other != position && layer_branch(candidate) == branch);
        if duplicate {
            Some(LAYER_BRANCH_DUPLICATE)
        } else if !existing && git_engine::validated_branch_name(branch).is_err() {
            Some(LAYER_BRANCH_INVALID)
        } else if existing && !known {
            Some(LAYER_BRANCH_GONE)
        } else if !existing && known {
            Some(LAYER_BRANCH_EXISTS)
        } else if owned.contains(branch) {
            Some(LAYER_BRANCH_IN_STACK)
        } else if let store::StackPlanLayerSource::Commits { oids } = &layer.source
            && oids.is_empty()
        {
            Some(LAYER_COMMITS_MISSING)
        } else {
            None
        }
    };
    layers.iter().enumerate().map(|(position, layer)| fault(position, layer)).collect()
}

fn plan_source(layer: &store::StackPlanLayer) -> git_engine::StackPlanSource {
    match &layer.source {
        store::StackPlanLayerSource::Existing { branch } => {
            git_engine::StackPlanSource::Existing { branch: branch.clone() }
        }
        store::StackPlanLayerSource::Commits { oids } => git_engine::StackPlanSource::Commits {
            branch_name: layer.branch_name.clone(),
            oids: oids.clone(),
        },
        store::StackPlanLayerSource::Empty => {
            git_engine::StackPlanSource::Empty { branch_name: layer.branch_name.clone() }
        }
    }
}

fn reject_owned_branches(
    services: &StackServices,
    store: &store::SqlStore,
    repository_identity: &str,
    draft: &store::StackPlanDraft,
) -> Result<()> {
    for stack in stacks_for_repository(services, store, repository_identity)? {
        let owned = stack
            .nodes
            .iter()
            .find(|node| draft.layers.iter().any(|layer| layer_branch(layer) == node.branch_name));
        if let Some(node) = owned {
            return Err(Error::Stack {
                reason: StackRejection::PlanBranchInStack {
                    branch_name: node.branch_name.clone(),
                    stack_id: stack.id.as_str().to_string(),
                    plan_name: draft.display_name.clone(),
                },
            });
        }
    }
    Ok(())
}

fn layer_titles(draft: &store::StackPlanDraft) -> Vec<(String, String)> {
    draft
        .layers
        .iter()
        .filter(|layer| !layer.title.is_empty())
        .map(|layer| (layer_branch(layer).to_string(), layer.title.clone()))
        .collect()
}

fn plan_stack(
    id: StackId,
    repository_identity: String,
    display_name: String,
    trunk_branch: &str,
    materialized: &[git_engine::MaterializedStackBranch],
) -> Stack {
    let mut nodes = Vec::with_capacity(materialized.len());
    let mut edges = Vec::with_capacity(materialized.len());
    let mut parent = trunk_branch;
    for branch in materialized {
        nodes.push(StackNode {
            branch_name: branch.branch_name.clone(),
            tip_oid: branch.tip_oid.clone(),
            provider_binding: None,
        });
        edges.push(StackEdge {
            child_branch: branch.branch_name.clone(),
            parent_branch: parent.to_string(),
            fork_oid: branch.fork_oid.clone(),
            primary: true,
        });
        parent = &branch.branch_name;
    }
    Stack {
        id,
        repository_identity,
        trunk_branch: trunk_branch.to_string(),
        display_name: Some(display_name),
        schema_version: STACK_SCHEMA_VERSION,
        provenance: StackProvenance::Native {},
        nodes,
        edges,
        native_chain_overrides: Vec::new(),
        frozen_branches: Vec::new(),
    }
}

fn roll_back(
    store: &store::SqlStore,
    repository_identity: &str,
    repo_path: &str,
    draft: &store::StackPlanDraft,
    materialized: &[git_engine::MaterializedStackBranch],
    titles: &[(String, String)],
) -> Result<()> {
    for (branch_name, _) in titles {
        store::discard_stack_plan_title(store, repository_identity, branch_name)?;
    }
    store::save_stack_plan_draft(store, repository_identity, draft)?;
    for branch in materialized.iter().filter(|branch| branch.created) {
        git_engine::delete_branch(
            repo_path,
            &BranchDeleteRequest {
                branch_name: branch.branch_name.clone(),
                force: true,
                expected_tip_oid: Some(branch.tip_oid.clone()),
            },
            git_engine::GitEnvironmentPolicy::ScrubInherited,
        )?;
    }
    Ok(())
}

pub fn primary_parent(nodes: &[StackNode], edges: &[StackEdge], index: usize) -> Option<usize> {
    let name = &nodes[index].branch_name;
    let edge = edges.iter().find(|edge| edge.primary && &edge.child_branch == name)?;
    nodes.iter().position(|node| node.branch_name == edge.parent_branch)
}

pub fn stack_order(nodes: &[StackNode], edges: &[StackEdge]) -> Vec<usize> {
    let parents: Vec<Option<usize>> =
        (0..nodes.len()).map(|index| primary_parent(nodes, edges, index)).collect();
    let mut order = Vec::with_capacity(parents.len());
    let mut pending: Vec<usize> =
        (0..parents.len()).rev().filter(|index| parents[*index].is_none()).collect();
    while let Some(index) = pending.pop() {
        order.push(index);
        pending.extend((0..parents.len()).rev().filter(|child| parents[*child] == Some(index)));
    }
    let seen = order.clone();
    order.extend((0..parents.len()).filter(|index| !seen.contains(index)));
    order.reverse();
    order
}
