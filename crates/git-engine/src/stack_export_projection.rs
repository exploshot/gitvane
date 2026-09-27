use std::collections::{BTreeMap, BTreeSet};

use shared_errors::{Error, StackRejection};
use shared_types::provider::{ProviderKind, ProviderRequestState};
pub use shared_types::{ChangeRequestKey, ProviderRepositoryKey, StackProviderSyncStep};
use shared_types::{
    StackNode, StackOverrideRejectionReason, StackProjectedBase, StackProjectedChain,
    StackProviderBinding, StackProviderProjection, StackRejectedOverride, StackUnprojectedEdge,
    StackUnprojectedReason,
};

use crate::stack_graph::{rejected, ValidatedStack};

pub const STACK_EXPORT_MAX_OBSERVED_ITEMS: usize = 1024;

const NATIVE_STACK_PROVIDER: ProviderKind = ProviderKind::GitHub;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedChangeRequest {
    pub key: ChangeRequestKey,
    pub target_branch: String,
    pub from_fork: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedNativeStackMember {
    pub number: u64,
    pub state: ProviderRequestState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedNativeStack {
    pub number: u64,
    pub members_bottom_to_top: Vec<ObservedNativeStackMember>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ObservedNativeStackSupport {
    Unavailable,
    Available { stacks: Vec<ObservedNativeStack> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedNativeStackRepository {
    pub repository: ProviderRepositoryKey,
    pub support: ObservedNativeStackSupport,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedProviderState {
    pub change_requests: Vec<ObservedChangeRequest>,
    pub native_stack_repositories: Vec<ObservedNativeStackRepository>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeStackFallbackReason {
    NativeStacksUnavailable,
    ForkOriginPullRequest { pull_request_number: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeStackFallback {
    pub repository: ProviderRepositoryKey,
    pub bottom_to_top_branches: Vec<String>,
    pub reason: NativeStackFallbackReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StackProviderSyncPlan {
    pub steps: Vec<StackProviderSyncStep>,
    pub native_fallbacks: Vec<NativeStackFallback>,
    pub rejections: Vec<StackRejection>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NativeEligibility {
    Join,
    Unbound,
    ProviderWithoutNativeStacks,
    NotOpen,
    CrossRepository,
    ParentNotNative,
    Eligible,
}

impl NativeEligibility {
    fn override_rejection(self) -> Option<StackOverrideRejectionReason> {
        match self {
            Self::Join => Some(StackOverrideRejectionReason::ChildIsJoin),
            Self::Unbound => Some(StackOverrideRejectionReason::ChildUnbound),
            Self::ProviderWithoutNativeStacks => {
                Some(StackOverrideRejectionReason::ProviderWithoutNativeStacks)
            }
            Self::NotOpen => Some(StackOverrideRejectionReason::ChangeRequestNotOpen),
            Self::CrossRepository => Some(StackOverrideRejectionReason::CrossRepository),
            Self::ParentNotNative => Some(StackOverrideRejectionReason::ForkNotNative),
            Self::Eligible => None,
        }
    }
}

struct FanOutLoss<'a> {
    child: &'a str,
    parent: &'a str,
    winner: &'a str,
}

struct ProjectionGraph<'a> {
    trunk_branch: &'a str,
    nodes_by_name: BTreeMap<&'a str, &'a StackNode>,
    primary_parent_by_child: BTreeMap<&'a str, &'a str>,
    join_children: BTreeSet<&'a str>,
    children_by_parent: BTreeMap<&'a str, Vec<&'a str>>,
}

impl<'a> ProjectionGraph<'a> {
    fn binding_of(&self, branch: &str) -> Option<&'a StackProviderBinding> {
        if branch == self.trunk_branch {
            return None;
        }
        self.nodes_by_name.get(branch).and_then(|node| node.provider_binding.as_ref())
    }

    fn crosses_repository(&self, child: &str, parent: &str) -> bool {
        match (self.binding_of(child), self.binding_of(parent)) {
            (Some(own), Some(parent_binding)) => {
                let parent_source_repository_id = match &parent_binding.source_repository_id {
                    Some(repository_id) => repository_id.as_str(),
                    None => parent_binding.remote_repository_id.as_str(),
                };
                own.provider != parent_binding.provider
                    || own.remote_repository_id != parent_source_repository_id
            }
            _ => false,
        }
    }

    fn is_native_root(&self, parent: &str, native_edges: &BTreeSet<&str>) -> bool {
        parent == self.trunk_branch
            || native_edges.contains(parent)
            || self
                .binding_of(parent)
                .is_some_and(|binding| binding.state == ProviderRequestState::Merged)
    }

    fn eligibility(
        &self,
        child: &str,
        parent: &str,
        native_edges: &BTreeSet<&str>,
    ) -> NativeEligibility {
        if self.join_children.contains(child) {
            return NativeEligibility::Join;
        }
        let Some(own) = self.binding_of(child) else {
            return NativeEligibility::Unbound;
        };
        if own.provider != NATIVE_STACK_PROVIDER {
            return NativeEligibility::ProviderWithoutNativeStacks;
        }
        if own.state != ProviderRequestState::Open {
            return NativeEligibility::NotOpen;
        }
        if self.crosses_repository(child, parent)
            || self
                .binding_of(parent)
                .is_some_and(|parent_binding| repository_key(own) != repository_key(parent_binding))
        {
            return NativeEligibility::CrossRepository;
        }
        if !self.is_native_root(parent, native_edges) {
            return NativeEligibility::ParentNotNative;
        }
        NativeEligibility::Eligible
    }
}

pub fn project_for_providers(validated: &ValidatedStack) -> StackProviderProjection {
    let stack = validated.stack();
    let mut graph = ProjectionGraph {
        trunk_branch: stack.trunk_branch.as_str(),
        nodes_by_name: stack.nodes.iter().map(|node| (node.branch_name.as_str(), node)).collect(),
        primary_parent_by_child: BTreeMap::new(),
        join_children: BTreeSet::new(),
        children_by_parent: BTreeMap::new(),
    };

    let mut unprojected_edges: Vec<StackUnprojectedEdge> = Vec::new();
    for edge in &stack.edges {
        if edge.primary {
            graph
                .primary_parent_by_child
                .insert(edge.child_branch.as_str(), edge.parent_branch.as_str());
        } else {
            graph.join_children.insert(edge.child_branch.as_str());
            unprojected_edges.push(unprojected(
                &edge.child_branch,
                &edge.parent_branch,
                StackUnprojectedReason::SecondaryParent,
            ));
        }
    }
    let mut children_by_parent: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (&child, &parent) in &graph.primary_parent_by_child {
        children_by_parent.entry(parent).or_default().push(child);
    }
    graph.children_by_parent = children_by_parent;

    let overrides_by_fork: BTreeMap<&str, &str> = stack
        .native_chain_overrides
        .iter()
        .map(|entry| (entry.fork_branch.as_str(), entry.native_child_branch.as_str()))
        .collect();

    let mut native_edges: BTreeSet<&str> = BTreeSet::new();
    let mut fan_out_losses: Vec<FanOutLoss<'_>> = Vec::new();
    let mut rejected_overrides: Vec<StackRejectedOverride> = Vec::new();
    let fork_order = std::iter::once(graph.trunk_branch)
        .chain(validated.ordered_nodes().iter().map(|node| node.branch_name.as_str()));
    for fork in fork_order {
        let Some(children) = graph.children_by_parent.get(fork) else {
            continue;
        };
        let override_child = overrides_by_fork.get(fork).copied();
        let mut candidates_by_repository: BTreeMap<ProviderRepositoryKey, Vec<(u64, &str)>> =
            BTreeMap::new();
        for &child in children {
            let eligibility = graph.eligibility(child, fork, &native_edges);
            if override_child == Some(child) {
                if let Some(reason) = eligibility.override_rejection() {
                    rejected_overrides.push(StackRejectedOverride {
                        fork_branch: fork.to_string(),
                        native_child_branch: child.to_string(),
                        reason,
                    });
                }
            }
            if eligibility != NativeEligibility::Eligible {
                continue;
            }
            if let Some(binding) = graph.binding_of(child) {
                candidates_by_repository
                    .entry(repository_key(binding))
                    .or_default()
                    .push((binding.change_request_number, child));
            }
        }
        for candidates in candidates_by_repository.into_values() {
            let overridden = candidates
                .iter()
                .map(|&(_, branch)| branch)
                .find(|&branch| override_child == Some(branch));
            let lowest = candidates.iter().min().map(|&(_, branch)| branch);
            let Some(winner) = overridden.or(lowest) else {
                continue;
            };
            native_edges.insert(winner);
            for &(_, loser) in candidates.iter().filter(|&&(_, branch)| branch != winner) {
                fan_out_losses.push(FanOutLoss { child: loser, parent: fork, winner });
            }
        }
    }

    let native_chains = native_chains(validated, &graph, &mut native_edges);
    let promoted: BTreeSet<&str> =
        native_chains.iter().flat_map(|chain| chain.iter().copied()).collect();
    for loss in fan_out_losses.iter().filter(|loss| promoted.contains(loss.winner)) {
        unprojected_edges.push(unprojected(
            loss.child,
            loss.parent,
            StackUnprojectedReason::FanOutSibling,
        ));
    }
    let base_chains = base_chains(validated, &graph, &native_edges);

    let mut change_request_bases: Vec<StackProjectedBase> = Vec::new();
    for (&child, &parent) in &graph.primary_parent_by_child {
        if graph.crosses_repository(child, parent) {
            unprojected_edges.push(unprojected(
                child,
                parent,
                StackUnprojectedReason::CrossRepository,
            ));
            continue;
        }
        let open = graph
            .binding_of(child)
            .is_some_and(|binding| binding.state == ProviderRequestState::Open);
        if open {
            change_request_bases.push(StackProjectedBase {
                branch_name: child.to_string(),
                target_branch: parent.to_string(),
            });
        }
    }

    unprojected_edges.sort_by(|left, right| {
        (&left.child_branch, &left.parent_branch).cmp(&(&right.child_branch, &right.parent_branch))
    });
    rejected_overrides.sort_by(|left, right| left.fork_branch.cmp(&right.fork_branch));

    StackProviderProjection {
        stack_id: stack.id.clone(),
        native_child_by_branch: native_chains
            .iter()
            .flat_map(|chain| chain.windows(2))
            .map(|pair| (pair[0].to_string(), pair[1].to_string()))
            .collect(),
        native_chains: into_sorted_chains(native_chains),
        base_chains: into_sorted_chains(base_chains),
        change_request_bases,
        unprojected_edges,
        rejected_overrides,
    }
}

fn unprojected(child: &str, parent: &str, reason: StackUnprojectedReason) -> StackUnprojectedEdge {
    StackUnprojectedEdge {
        child_branch: child.to_string(),
        parent_branch: parent.to_string(),
        reason,
    }
}

fn repository_key(binding: &StackProviderBinding) -> ProviderRepositoryKey {
    ProviderRepositoryKey {
        provider: binding.provider,
        remote_repository_id: binding.remote_repository_id.clone(),
    }
}

fn change_request_key(binding: &StackProviderBinding) -> ChangeRequestKey {
    ChangeRequestKey { repository: repository_key(binding), number: binding.change_request_number }
}

fn walk_chain<'a>(bottom: &'a str, next_by_parent: &BTreeMap<&'a str, &'a str>) -> Vec<&'a str> {
    let mut chain = vec![bottom];
    let mut current = bottom;
    while let Some(&next) = next_by_parent.get(current) {
        chain.push(next);
        current = next;
    }
    chain
}

fn native_chains<'a>(
    validated: &'a ValidatedStack,
    graph: &ProjectionGraph<'a>,
    native_edges: &mut BTreeSet<&'a str>,
) -> Vec<Vec<&'a str>> {
    let mut native_child_by_parent: BTreeMap<&'a str, &'a str> = BTreeMap::new();
    for &child in native_edges.iter() {
        if let Some(&parent) = graph.primary_parent_by_child.get(child) {
            if native_edges.contains(parent) {
                native_child_by_parent.insert(parent, child);
            }
        }
    }
    let mut chains: Vec<Vec<&'a str>> = Vec::new();
    for node in validated.ordered_nodes() {
        let branch = node.branch_name.as_str();
        let is_bottom = native_edges.contains(branch)
            && graph
                .primary_parent_by_child
                .get(branch)
                .is_some_and(|&parent| !native_edges.contains(parent));
        if !is_bottom {
            continue;
        }
        let chain = walk_chain(branch, &native_child_by_parent);
        if chain.len() > 1 {
            chains.push(chain);
        } else {
            native_edges.remove(branch);
        }
    }
    chains
}

fn base_chains<'a>(
    validated: &'a ValidatedStack,
    graph: &ProjectionGraph<'a>,
    native_edges: &BTreeSet<&'a str>,
) -> Vec<Vec<&'a str>> {
    let mut base_children_by_parent: BTreeMap<&'a str, Vec<&'a str>> = BTreeMap::new();
    for (&child, &parent) in &graph.primary_parent_by_child {
        if !native_edges.contains(child) {
            base_children_by_parent.entry(parent).or_default().push(child);
        }
    }
    let mut sole_base_child_by_parent: BTreeMap<&'a str, &'a str> = BTreeMap::new();
    for (&parent, children) in &base_children_by_parent {
        let parent_is_base_node =
            graph.primary_parent_by_child.contains_key(parent) && !native_edges.contains(parent);
        if let (true, [only]) = (parent_is_base_node, children.as_slice()) {
            sole_base_child_by_parent.insert(parent, *only);
        }
    }
    let continued: BTreeSet<&str> = sole_base_child_by_parent.values().copied().collect();
    let mut chains: Vec<Vec<&'a str>> = Vec::new();
    for node in validated.ordered_nodes() {
        let branch = node.branch_name.as_str();
        let is_bottom = graph.primary_parent_by_child.contains_key(branch)
            && !native_edges.contains(branch)
            && !continued.contains(branch);
        if is_bottom {
            chains.push(walk_chain(branch, &sole_base_child_by_parent));
        }
    }
    chains
}

fn into_sorted_chains(chains: Vec<Vec<&str>>) -> Vec<StackProjectedChain> {
    let mut projected: Vec<StackProjectedChain> = chains
        .into_iter()
        .map(|chain| StackProjectedChain {
            bottom_to_top_branches: chain.into_iter().map(str::to_string).collect(),
        })
        .collect();
    projected.sort_by(|left, right| {
        left.bottom_to_top_branches.first().cmp(&right.bottom_to_top_branches.first())
    });
    projected
}

pub fn diff_against_observed(
    validated: &ValidatedStack,
    projection: &StackProviderProjection,
    observed: &ObservedProviderState,
) -> Result<StackProviderSyncPlan, Error> {
    let item_count = observed_item_count(observed);
    if item_count > STACK_EXPORT_MAX_OBSERVED_ITEMS {
        return Err(rejected(StackRejection::ObservedProviderItemsExceeded {
            count: item_count,
            max: STACK_EXPORT_MAX_OBSERVED_ITEMS,
        }));
    }

    let bindings_by_branch: BTreeMap<&str, &StackProviderBinding> = validated
        .stack()
        .nodes
        .iter()
        .filter_map(|node| {
            node.provider_binding.as_ref().map(|binding| (node.branch_name.as_str(), binding))
        })
        .collect();

    let ObservationIndex { observed_by_key, support_by_repository } = index_observations(observed)?;
    let retargets = plan_retargets(projection, &bindings_by_branch, &observed_by_key)?;
    let (native_fallbacks, desired_by_repository) = classify_native_chains(
        projection,
        &bindings_by_branch,
        &observed_by_key,
        &support_by_repository,
    )?;
    let (unstacks, additions, creations) = plan_native_stack_steps(
        &bindings_by_branch,
        &support_by_repository,
        &desired_by_repository,
    )?;
    let rejections: Vec<StackRejection> = projection
        .rejected_overrides
        .iter()
        .map(|entry| StackRejection::NativeChainOverrideIneligible {
            fork_branch: entry.fork_branch.clone(),
            native_child_branch: entry.native_child_branch.clone(),
        })
        .collect();

    let steps: Vec<StackProviderSyncStep> =
        unstacks.into_iter().chain(retargets).chain(additions).chain(creations).collect();
    Ok(StackProviderSyncPlan { steps, native_fallbacks, rejections })
}

type BindingsByBranch<'a> = BTreeMap<&'a str, &'a StackProviderBinding>;
type ObservedByKey<'a> = BTreeMap<&'a ChangeRequestKey, &'a ObservedChangeRequest>;
type SupportByRepository<'a> = BTreeMap<&'a ProviderRepositoryKey, &'a ObservedNativeStackSupport>;
type DesiredByRepository = BTreeMap<ProviderRepositoryKey, Vec<Vec<u64>>>;
type NativeSteps =
    (Vec<StackProviderSyncStep>, Vec<StackProviderSyncStep>, Vec<StackProviderSyncStep>);

struct ObservationIndex<'a> {
    observed_by_key: ObservedByKey<'a>,
    support_by_repository: SupportByRepository<'a>,
}

fn index_observations(observed: &ObservedProviderState) -> Result<ObservationIndex<'_>, Error> {
    let mut observed_by_key: BTreeMap<&ChangeRequestKey, &ObservedChangeRequest> = BTreeMap::new();
    for change_request in &observed.change_requests {
        if observed_by_key.insert(&change_request.key, change_request).is_some() {
            return Err(duplicate_observation(
                &change_request.key.repository,
                change_request.key.number,
            ));
        }
    }
    let mut support_by_repository: BTreeMap<&ProviderRepositoryKey, &ObservedNativeStackSupport> =
        BTreeMap::new();
    for repository in &observed.native_stack_repositories {
        if support_by_repository.insert(&repository.repository, &repository.support).is_some() {
            return Err(rejected(StackRejection::ObservedNativeStackRepositoryDuplicate {
                remote_repository_id: repository.repository.remote_repository_id.clone(),
            }));
        }
    }

    Ok(ObservationIndex { observed_by_key, support_by_repository })
}

fn plan_retargets(
    projection: &StackProviderProjection,
    bindings_by_branch: &BindingsByBranch<'_>,
    observed_by_key: &ObservedByKey<'_>,
) -> Result<Vec<StackProviderSyncStep>, Error> {
    let mut retargets: Vec<StackProviderSyncStep> = Vec::new();
    for base in &projection.change_request_bases {
        let binding = binding_for(bindings_by_branch, &base.branch_name)?;
        let key = change_request_key(binding);
        let observed_change_request = observed_for(observed_by_key, &key, &base.branch_name)?;
        if observed_change_request.target_branch != base.target_branch {
            retargets.push(StackProviderSyncStep::RetargetChangeRequestBase {
                change_request: key,
                branch_name: base.branch_name.clone(),
                target_branch: base.target_branch.clone(),
            });
        }
    }

    Ok(retargets)
}

fn classify_native_chains(
    projection: &StackProviderProjection,
    bindings_by_branch: &BindingsByBranch<'_>,
    observed_by_key: &ObservedByKey<'_>,
    support_by_repository: &SupportByRepository<'_>,
) -> Result<(Vec<NativeStackFallback>, DesiredByRepository), Error> {
    let mut native_fallbacks: Vec<NativeStackFallback> = Vec::new();
    let mut desired_by_repository: BTreeMap<ProviderRepositoryKey, Vec<Vec<u64>>> = BTreeMap::new();
    for chain in &projection.native_chains {
        let mut repository: Option<ProviderRepositoryKey> = None;
        let mut numbers: Vec<u64> = Vec::with_capacity(chain.bottom_to_top_branches.len());
        let mut fork_origin: Option<u64> = None;
        for branch in &chain.bottom_to_top_branches {
            let key = change_request_key(binding_for(bindings_by_branch, branch)?);
            let chain_repository = repository.get_or_insert_with(|| key.repository.clone());
            if *chain_repository != key.repository {
                return Err(rejected(StackRejection::NativeChainCrossesRepositories {
                    branch_name: branch.clone(),
                }));
            }
            if observed_for(observed_by_key, &key, branch)?.from_fork && fork_origin.is_none() {
                fork_origin = Some(key.number);
            }
            numbers.push(key.number);
        }
        let Some(repository) = repository else {
            continue;
        };
        let support = support_by_repository.get(&repository).copied().ok_or_else(|| {
            rejected(StackRejection::NativeStackCapabilityUnobserved {
                remote_repository_id: repository.remote_repository_id.clone(),
            })
        })?;
        let fallback_reason = match (support, fork_origin) {
            (ObservedNativeStackSupport::Unavailable, _) => {
                Some(NativeStackFallbackReason::NativeStacksUnavailable)
            }
            (ObservedNativeStackSupport::Available { .. }, Some(pull_request_number)) => {
                Some(NativeStackFallbackReason::ForkOriginPullRequest { pull_request_number })
            }
            (ObservedNativeStackSupport::Available { .. }, None) => None,
        };
        match fallback_reason {
            Some(reason) => native_fallbacks.push(NativeStackFallback {
                repository,
                bottom_to_top_branches: chain.bottom_to_top_branches.clone(),
                reason,
            }),
            None => desired_by_repository.entry(repository).or_default().push(numbers),
        }
    }

    Ok((native_fallbacks, desired_by_repository))
}

fn plan_native_stack_steps(
    bindings_by_branch: &BindingsByBranch<'_>,
    support_by_repository: &SupportByRepository<'_>,
    desired_by_repository: &DesiredByRepository,
) -> Result<NativeSteps, Error> {
    let mut own_numbers_by_repository: BTreeMap<ProviderRepositoryKey, BTreeSet<u64>> =
        BTreeMap::new();
    for binding in bindings_by_branch.values() {
        own_numbers_by_repository
            .entry(repository_key(binding))
            .or_default()
            .insert(binding.change_request_number);
    }

    let mut unstacks: Vec<StackProviderSyncStep> = Vec::new();
    let mut additions: Vec<StackProviderSyncStep> = Vec::new();
    let mut creations: Vec<StackProviderSyncStep> = Vec::new();
    for (&repository, &support) in support_by_repository {
        let ObservedNativeStackSupport::Available { stacks } = support else {
            continue;
        };
        let Some(own_numbers) = own_numbers_by_repository.get(repository) else {
            continue;
        };
        let open_stacks = open_members_of(repository, stacks)?;
        let relevant: Vec<(u64, &[u64])> = open_stacks
            .iter()
            .filter(|(_, members)| members.iter().any(|number| own_numbers.contains(number)))
            .map(|(stack_number, members)| (*stack_number, members.as_slice()))
            .collect();
        let mut consumed: BTreeSet<u64> = BTreeSet::new();
        let desired_chains = desired_by_repository.get(repository).map(Vec::as_slice);
        for desired in desired_chains.into_iter().flatten() {
            let reusable = relevant
                .iter()
                .filter(|&&(stack_number, members)| {
                    !consumed.contains(&stack_number)
                        && members.iter().all(|number| own_numbers.contains(number))
                })
                .map(|&(stack_number, members)| {
                    (common_prefix_len(members, desired), stack_number, members)
                })
                .filter(|&(common, _, _)| common > 0)
                .max_by(|left, right| left.0.cmp(&right.0).then(right.1.cmp(&left.1)));
            match reusable {
                Some((common, stack_number, members)) => {
                    consumed.insert(stack_number);
                    for &number in members.iter().skip(common).rev() {
                        unstacks.push(StackProviderSyncStep::UnstackPullRequest {
                            pull_request: pull_request_key(repository, number),
                            stack_number,
                        });
                    }
                    for &number in desired.iter().skip(common) {
                        additions.push(StackProviderSyncStep::AddToNativeStack {
                            pull_request: pull_request_key(repository, number),
                            stack_number,
                        });
                    }
                }
                None => creations.push(StackProviderSyncStep::CreateNativeStack {
                    repository: repository.clone(),
                    pull_requests_bottom_to_top: desired.clone(),
                }),
            }
        }
        for &(stack_number, members) in &relevant {
            if consumed.contains(&stack_number) {
                continue;
            }
            let own_members =
                members.iter().rev().copied().filter(|number| own_numbers.contains(number));
            for number in own_members {
                unstacks.push(StackProviderSyncStep::UnstackPullRequest {
                    pull_request: pull_request_key(repository, number),
                    stack_number,
                });
            }
        }
    }

    Ok((unstacks, additions, creations))
}

fn observed_item_count(observed: &ObservedProviderState) -> usize {
    let repository_items: usize = observed
        .native_stack_repositories
        .iter()
        .map(|repository| match &repository.support {
            ObservedNativeStackSupport::Unavailable => 1,
            ObservedNativeStackSupport::Available { stacks } => {
                1 + stacks.iter().map(|stack| 1 + stack.members_bottom_to_top.len()).sum::<usize>()
            }
        })
        .sum();
    observed.change_requests.len() + repository_items
}

fn open_members_of(
    repository: &ProviderRepositoryKey,
    stacks: &[ObservedNativeStack],
) -> Result<Vec<(u64, Vec<u64>)>, Error> {
    let mut seen_stacks: BTreeSet<u64> = BTreeSet::new();
    let mut seen_members: BTreeSet<u64> = BTreeSet::new();
    let mut open_stacks: Vec<(u64, Vec<u64>)> = Vec::with_capacity(stacks.len());
    for stack in stacks {
        if !seen_stacks.insert(stack.number) {
            return Err(duplicate_observation(repository, stack.number));
        }
        let mut open: Vec<u64> = Vec::with_capacity(stack.members_bottom_to_top.len());
        for member in &stack.members_bottom_to_top {
            if !seen_members.insert(member.number) {
                return Err(duplicate_observation(repository, member.number));
            }
            if member.state == ProviderRequestState::Open {
                open.push(member.number);
            }
        }
        open_stacks.push((stack.number, open));
    }
    Ok(open_stacks)
}

fn duplicate_observation(repository: &ProviderRepositoryKey, number: u64) -> Error {
    rejected(StackRejection::ObservedProviderDuplicate {
        remote_repository_id: repository.remote_repository_id.clone(),
        number,
    })
}

fn pull_request_key(repository: &ProviderRepositoryKey, number: u64) -> ChangeRequestKey {
    ChangeRequestKey { repository: repository.clone(), number }
}

fn binding_for<'a>(
    bindings_by_branch: &BTreeMap<&str, &'a StackProviderBinding>,
    branch_name: &str,
) -> Result<&'a StackProviderBinding, Error> {
    bindings_by_branch.get(branch_name).copied().ok_or_else(|| {
        rejected(StackRejection::ProviderBindingIncomplete { branch_name: branch_name.to_string() })
    })
}

fn observed_for<'a>(
    observed_by_key: &BTreeMap<&ChangeRequestKey, &'a ObservedChangeRequest>,
    key: &ChangeRequestKey,
    branch_name: &str,
) -> Result<&'a ObservedChangeRequest, Error> {
    observed_by_key.get(key).copied().ok_or_else(|| {
        rejected(StackRejection::ObservedChangeRequestMissing {
            branch_name: branch_name.to_string(),
            change_request_number: key.number,
        })
    })
}

fn common_prefix_len(observed: &[u64], desired: &[u64]) -> usize {
    observed.iter().zip(desired.iter()).take_while(|(left, right)| left == right).count()
}
