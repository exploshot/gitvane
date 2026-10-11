use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;

use git2::{BranchType, ErrorCode, Oid, Repository};
use sha2::{Digest, Sha256};
use shared_errors::{Error, StackRejection};
use shared_types::provider::ProviderRequestState;
use shared_types::{
    ObservedBranchTip, STACK_SCHEMA_VERSION, Stack, StackEdge, StackId, StackNavigationView,
    StackNode, StackProvenance, StackProviderBinding, StackReconciliation,
};

use crate::ref_prefixes::{LOCAL_BRANCH_REF_PREFIX, REMOTE_BRANCH_REF_PREFIX};
use crate::repository::{git_err, open_repository};
use crate::stack_graph::{
    BlockedJoin, CommitAncestry, JoinGateQuery, JoinMergeGate, ValidatedStack, reconcile_stack,
    rejected, validate_stack, validated_branch_name,
};
use crate::stack_merge_detection::{STACK_MERGE_DETECTION_MAX_COMMITS, StackMergeDetector};
use crate::stack_navigation::stack_navigation_view;
use crate::validation::{canonical_oid, validated_oid};

pub const STACK_ANCESTRY_MAX_COMMITS: usize = 200_000;
pub const STACK_DISCOVERY_MAX_BRANCHES: usize = 4_096;

const WALK_BOUND_RANGE: RangeInclusive<usize> = 1..=STACK_ANCESTRY_MAX_COMMITS;
const DISCOVERED_STACK_MIN_NODES: usize = 2;
const DISCOVERED_STACK_ID_PREFIX: &str = "discovered-";
const LOCAL_DISCOVERY_SOURCE: &str = "local";
const PROVIDER_DISCOVERY_SOURCE: &str = "provider";
const ORIGIN_HEAD_REF: &str = "refs/remotes/origin/HEAD";
const ORIGIN_BRANCH_REF_PREFIX: &str = "refs/remotes/origin/";
const COMMON_TRUNK_BRANCHES: [&str; 4] = ["main", "master", "trunk", "develop"];
const DEFAULT_BRANCH_CONFIG: &str = "init.defaultBranch";
const STACK_ID_FIELD_SEPARATOR: [u8; 1] = [0];
const OPERATION: &str = "stack_repository";
const WALK_BOUND_REASON: &str = "stack ancestry walk bound is outside the supported range";
const NON_UTF8_BRANCH_REASON: &str = "local branch name is not valid UTF-8";
const NON_CANONICAL_OID_REASON: &str = "commit OID must be a full lowercase hex object id";
const MIXED_REMOTE_REASON: &str =
    "provider base links must share one provider and remote repository";
const STACK_NAME_MAX_CHARS: usize = 128;
const INVALID_STACK_NAME: &str =
    "stack name must be nonempty, at most 128 characters, and contain no controls";
const SAME_INITIAL_BRANCH: &str = "initial branch must differ from trunk";
const INITIAL_BRANCH_UNRELATED: &str = "initial branch and trunk have no common ancestor";
const INITIAL_BRANCH_NOT_AHEAD: &str = "initial branch has no commits above trunk";

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderBaseLink {
    pub head_branch: String,
    pub binding: StackProviderBinding,
}

#[derive(Debug)]
pub struct RejectedStackCandidate {
    pub branch_names: Vec<String>,
    pub reason: StackRejection,
    trunk_fork_oids: Vec<String>,
}

#[derive(Debug)]
pub struct StackDiscovery {
    pub stacks: Vec<ValidatedStack>,
    pub rejected: Vec<RejectedStackCandidate>,
}

pub struct StackRepository {
    repository: Repository,
    repo_path: String,
    max_walk_commits: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WalkLine {
    AllParents,
    FirstParent,
}

struct LocalCandidate {
    tip: Oid,
    trunk_fork: Oid,
    own_commits: BTreeSet<Oid>,
    positions: Vec<Oid>,
    committed_positions: BTreeSet<Oid>,
}

impl CommitAncestry for StackRepository {
    fn is_ancestor(&self, candidate_oid: &str, descendant_oid: &str) -> Result<bool, Error> {
        let descendant = self.existing_commit(descendant_oid)?;
        let Some(candidate) = self.stored_commit(candidate_oid)? else {
            return Ok(false);
        };
        if candidate == descendant {
            return Ok(true);
        }
        if self.fork_point(candidate, descendant)? != Some(candidate) {
            return Ok(false);
        }
        let hidden = self.commit_parents(candidate)?;
        self.bounded_walk(descendant, &hidden, WalkLine::AllParents, |visited| visited == candidate)
    }
}

impl JoinMergeGate for StackRepository {
    fn blocked_joins(
        &self,
        queries: &[JoinGateQuery],
        trunk_tip_oid: &str,
    ) -> Result<Vec<BlockedJoin>, Error> {
        if queries.is_empty() {
            return Ok(Vec::new());
        }
        let detector =
            StackMergeDetector::open(&self.repo_path, STACK_MERGE_DETECTION_MAX_COMMITS)?;
        queries
            .iter()
            .map(|query| {
                Ok(BlockedJoin {
                    branch_name: query.branch_name.clone(),
                    unmerged_secondary_parents: detector
                        .unmerged_secondary_parents(&query.secondary_parents, trunk_tip_oid)?,
                })
            })
            .collect()
    }
}

impl StackRepository {
    pub fn open(repo_path: &str, max_walk_commits: usize) -> Result<Self, Error> {
        if !WALK_BOUND_RANGE.contains(&max_walk_commits) {
            return Err(Error::Validation { reason: WALK_BOUND_REASON.to_string() });
        }
        Ok(Self {
            repository: open_repository(repo_path)?,
            repo_path: repo_path.to_string(),
            max_walk_commits,
        })
    }

    pub(crate) fn git_repository(&self) -> &Repository {
        &self.repository
    }

    pub fn branch_tip(&self, branch_name: &str) -> Result<String, Error> {
        Ok(self.branch_tip_oid(branch_name)?.to_string())
    }

    pub fn discover_local_stacks_auto(
        &self,
        repository_identity: &str,
    ) -> Result<StackDiscovery, Error> {
        match self.local_trunk_discovery(repository_identity)? {
            Some(discovery) => Ok(discovery),
            None => Ok(StackDiscovery { stacks: Vec::new(), rejected: Vec::new() }),
        }
    }

    fn local_trunk_discovery(
        &self,
        repository_identity: &str,
    ) -> Result<Option<StackDiscovery>, Error> {
        let local_tips = self.local_branch_tips()?;
        let origin_head = match self.repository.find_reference(ORIGIN_HEAD_REF) {
            Ok(reference) => reference
                .symbolic_target()
                .map_err(|error| git_err(OPERATION, error))?
                .and_then(|target| target.strip_prefix(ORIGIN_BRANCH_REF_PREFIX))
                .and_then(|branch| local_tips.get(branch).map(|tip| (branch.to_string(), *tip))),
            Err(error) if error.code() == ErrorCode::NotFound => None,
            Err(error) => return Err(git_err(OPERATION, error)),
        };
        if let Some((branch, tip)) = origin_head {
            return Ok(Some(self.current_trunk_discovery(repository_identity, &branch, tip)?));
        }
        let config = self.repository.config().map_err(|error| git_err(OPERATION, error))?;
        match config.get_string(DEFAULT_BRANCH_CONFIG) {
            Ok(branch) => {
                if let Some(tip) = local_tips.get(&branch)
                    && let Some(discovery) =
                        self.candidate_trunk_discovery(repository_identity, &branch, *tip)?
                {
                    return Ok(Some(discovery));
                }
            }
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(git_err(OPERATION, error)),
        }
        for branch in COMMON_TRUNK_BRANCHES {
            if let Some(tip) = local_tips.get(branch)
                && let Some(discovery) =
                    self.candidate_trunk_discovery(repository_identity, branch, *tip)?
            {
                return Ok(Some(discovery));
            }
        }
        Ok(None)
    }

    fn candidate_trunk_discovery(
        &self,
        repository_identity: &str,
        branch: &str,
        tip: Oid,
    ) -> Result<Option<StackDiscovery>, Error> {
        let discovery = self.current_trunk_discovery(repository_identity, branch, tip)?;
        if !discovery.stacks.is_empty() || !discovery.rejected.is_empty() {
            return Ok(Some(discovery));
        }
        Ok(None)
    }

    fn current_trunk_discovery(
        &self,
        repository_identity: &str,
        branch: &str,
        tip: Oid,
    ) -> Result<StackDiscovery, Error> {
        let mut discovery = self.discover_local_stacks(repository_identity, branch)?;
        let current_tip = tip.to_string();
        discovery.stacks.retain(|stack| {
            stack
                .stack()
                .edges
                .iter()
                .any(|edge| edge.parent_branch == branch && edge.fork_oid == current_tip)
        });
        let mut rejected = Vec::new();
        for candidate in discovery.rejected {
            if candidate.trunk_fork_oids.contains(&current_tip) {
                rejected.push(candidate);
            }
        }
        discovery.rejected = rejected;
        Ok(discovery)
    }

    pub fn create_initial_stack(
        &self,
        id: StackId,
        repository_identity: String,
        display_name: String,
        trunk_branch: String,
        initial_branch: String,
    ) -> Result<Stack, Error> {
        let name = display_name.trim();
        if name.is_empty()
            || name.chars().count() > STACK_NAME_MAX_CHARS
            || display_name.chars().any(char::is_control)
        {
            return Err(Error::Validation { reason: INVALID_STACK_NAME.to_string() });
        }
        validated_branch_name(&trunk_branch)?;
        validated_branch_name(&initial_branch)?;
        if trunk_branch == initial_branch {
            return Err(Error::Validation { reason: SAME_INITIAL_BRANCH.to_string() });
        }
        let trunk_tip = self.branch_tip(&trunk_branch)?;
        let initial_tip = self.branch_tip(&initial_branch)?;
        let fork_oid = self
            .merge_base(&trunk_tip, &initial_tip)?
            .ok_or_else(|| Error::Validation { reason: INITIAL_BRANCH_UNRELATED.to_string() })?;
        if fork_oid == initial_tip {
            return Err(Error::Validation { reason: INITIAL_BRANCH_NOT_AHEAD.to_string() });
        }
        let stack = Stack {
            id,
            repository_identity,
            trunk_branch: trunk_branch.clone(),
            display_name: Some(name.to_string()),
            schema_version: STACK_SCHEMA_VERSION,
            provenance: StackProvenance::Native {},
            nodes: vec![StackNode {
                branch_name: initial_branch.clone(),
                tip_oid: initial_tip,
                provider_binding: None,
            }],
            edges: vec![StackEdge {
                child_branch: initial_branch,
                parent_branch: trunk_branch,
                fork_oid,
                primary: true,
            }],
            native_chain_overrides: Vec::new(),
            frozen_branches: Vec::new(),
        };
        validate_stack(&stack, self)?;
        Ok(stack)
    }

    pub fn land_containment(&self, stack: &Stack, remote: &str) -> Result<String, Error> {
        if stack.nodes.is_empty() {
            return Err(rejected(StackRejection::LandEmpty {
                stack_id: stack.id.as_str().to_string(),
            }));
        }
        let validated = validate_stack(stack, self)?;
        let trunk_tip = self.remote_trunk_tip(remote, &stack.trunk_branch)?;
        let mut branches = Vec::new();
        for node in validated.ordered_nodes() {
            let observed_oid = self.branch_tip(&node.branch_name)?;
            if observed_oid != node.tip_oid {
                return Err(rejected(StackRejection::ExpectedTipMismatch {
                    branch_name: node.branch_name.clone(),
                    expected_oid: node.tip_oid.clone(),
                    observed_oid,
                }));
            }
            if self.merge_base(&node.tip_oid, &trunk_tip)?.as_deref() != Some(node.tip_oid.as_str())
            {
                branches.push(node.branch_name.clone());
            }
        }
        if !branches.is_empty() {
            return Err(rejected(StackRejection::LandHeadsOutsideTrunk {
                remote: remote.to_string(),
                trunk_branch: stack.trunk_branch.clone(),
                branches,
            }));
        }
        Ok(trunk_tip)
    }

    fn remote_trunk_tip(&self, remote: &str, trunk_branch: &str) -> Result<String, Error> {
        let ref_name = format!("{REMOTE_BRANCH_REF_PREFIX}{remote}/{trunk_branch}");
        if !git2::Reference::is_valid_name(&ref_name) {
            return Err(rejected(StackRejection::LandTrunkUnavailable {
                remote: remote.to_string(),
                trunk_branch: trunk_branch.to_owned(),
            }));
        }
        match self.repository.find_remote(remote) {
            Ok(_) => {}
            Err(error) if error.code() == ErrorCode::NotFound => {
                return Err(rejected(StackRejection::LandTrunkUnavailable {
                    remote: remote.to_string(),
                    trunk_branch: trunk_branch.to_owned(),
                }));
            }
            Err(error) => return Err(git_err(OPERATION, error)),
        }
        let reference = match self.repository.find_reference(&ref_name) {
            Ok(reference) => reference,
            Err(error) if error.code() == ErrorCode::NotFound => {
                return Err(rejected(StackRejection::LandTrunkUnavailable {
                    remote: remote.to_string(),
                    trunk_branch: trunk_branch.to_owned(),
                }));
            }
            Err(error) => return Err(git_err(OPERATION, error)),
        };
        let trunk_tip = reference
            .target()
            .ok_or_else(|| {
                rejected(StackRejection::LandTrunkUnavailable {
                    remote: remote.to_string(),
                    trunk_branch: trunk_branch.to_owned(),
                })
            })?
            .to_string();
        Ok(trunk_tip)
    }

    pub fn land_head_containment(
        &self,
        stack_id: &str,
        remote: &str,
        trunk_branch: &str,
        trunk_tip_oid: &str,
        live_trunk_tip_oid: &str,
        heads: &[(&str, &str)],
    ) -> Result<String, Error> {
        let observed_trunk_tip = live_trunk_tip_oid.to_owned();
        let observed_trunk_oid = canonical_oid(&observed_trunk_tip, NON_CANONICAL_OID_REASON)?;
        let preview_trunk_oid = canonical_oid(trunk_tip_oid, NON_CANONICAL_OID_REASON)?;
        match self.repository.find_commit(observed_trunk_oid) {
            Ok(_) => {}
            Err(error) if error.code() == ErrorCode::NotFound => {
                return Err(rejected(StackRejection::LandTrunkUnavailable {
                    remote: remote.to_owned(),
                    trunk_branch: trunk_branch.to_owned(),
                }));
            }
            Err(error) => return Err(git_err(OPERATION, error)),
        }
        if observed_trunk_oid != preview_trunk_oid
            && self.merge_base(trunk_tip_oid, &observed_trunk_tip)?.as_deref()
                != Some(trunk_tip_oid)
        {
            return Err(rejected(StackRejection::LandPreviewStale {
                stack_id: stack_id.to_owned(),
            }));
        }
        let mut branches = Vec::new();
        for (branch_name, head_oid) in heads {
            let observed_oid = self.branch_tip(branch_name)?;
            if observed_oid != *head_oid {
                return Err(rejected(StackRejection::ExpectedTipMismatch {
                    branch_name: (*branch_name).to_owned(),
                    expected_oid: (*head_oid).to_owned(),
                    observed_oid,
                }));
            }
            if self.merge_base(head_oid, &observed_trunk_tip)?.as_deref() != Some(*head_oid) {
                branches.push((*branch_name).to_owned());
            }
        }
        if !branches.is_empty() {
            return Err(rejected(StackRejection::LandHeadsOutsideTrunk {
                remote: remote.to_owned(),
                trunk_branch: trunk_branch.to_owned(),
                branches,
            }));
        }
        Ok(observed_trunk_tip)
    }

    pub fn merge_base(&self, one_oid: &str, two_oid: &str) -> Result<Option<String>, Error> {
        let one = canonical_oid(one_oid, NON_CANONICAL_OID_REASON)?;
        let two = canonical_oid(two_oid, NON_CANONICAL_OID_REASON)?;
        match self.repository.merge_base(one, two) {
            Ok(base) => Ok(Some(base.to_string())),
            Err(err) if err.code() == ErrorCode::NotFound => Ok(None),
            Err(err) => Err(git_err(OPERATION, err)),
        }
    }

    pub fn observed_branch_tips(
        &self,
        validated: &ValidatedStack,
    ) -> Result<Vec<ObservedBranchTip>, Error> {
        let stack = validated.stack();
        let mut branch_names: BTreeSet<&str> = BTreeSet::new();
        branch_names.insert(stack.trunk_branch.as_str());
        branch_names.extend(stack.nodes.iter().map(|node| node.branch_name.as_str()));
        branch_names
            .into_iter()
            .map(|branch_name| {
                Ok(ObservedBranchTip {
                    branch_name: branch_name.to_string(),
                    current_tip_oid: self.branch_tip(branch_name)?,
                })
            })
            .collect()
    }

    pub fn reconcile(&self, validated: &ValidatedStack) -> Result<Vec<StackReconciliation>, Error> {
        let stack = validated.stack();
        let branches: BTreeSet<&str> = std::iter::once(stack.trunk_branch.as_str())
            .chain(stack.nodes.iter().map(|node| node.branch_name.as_str()))
            .collect();
        let mut observed = Vec::with_capacity(branches.len());
        for branch_name in branches {
            match self.branch_tip(branch_name) {
                Ok(current_tip_oid) => observed.push(ObservedBranchTip {
                    branch_name: branch_name.to_string(),
                    current_tip_oid,
                }),
                Err(Error::GitRefNotFound { .. }) => continue,
                Err(error) => return Err(error),
            }
        }
        reconcile_stack(validated, &observed, self)
    }

    pub fn navigation_view(
        &self,
        validated: &ValidatedStack,
        branch_name: &str,
    ) -> Result<StackNavigationView, Error> {
        let observed = self.observed_branch_tips(validated)?;
        stack_navigation_view(validated, branch_name, &observed, self)
    }

    pub fn discover_local_stacks(
        &self,
        repository_identity: &str,
        trunk_branch: &str,
    ) -> Result<StackDiscovery, Error> {
        let trunk_tip = self.branch_tip_oid(trunk_branch)?;
        let local_tips = self.local_branch_tips()?;
        let mut candidates: BTreeMap<&str, LocalCandidate> = BTreeMap::new();
        for (branch_name, tip) in &local_tips {
            if branch_name == trunk_branch {
                continue;
            }
            let Some(trunk_fork) = self.fork_point(*tip, trunk_tip)? else {
                continue;
            };
            let own_commits = self.own_commits(*tip, trunk_tip, WalkLine::AllParents)?;
            if own_commits.is_empty() {
                continue;
            }
            let (positions, committed_positions) = self.branch_positions(branch_name, *tip)?;
            candidates.insert(
                branch_name,
                LocalCandidate {
                    tip: *tip,
                    trunk_fork,
                    own_commits,
                    positions,
                    committed_positions,
                },
            );
        }
        let first_parent_lines: BTreeMap<&str, BTreeSet<Oid>> = candidates
            .iter()
            .map(|(name, candidate)| {
                self.own_commits(candidate.tip, trunk_tip, WalkLine::FirstParent)
                    .map(|line| (*name, line))
            })
            .collect::<Result<_, _>>()?;
        let merged: BTreeSet<&str> = candidates
            .iter()
            .filter_map(|(branch_name, candidate)| {
                candidates.iter().find_map(|(other_name, other)| {
                    if other_name == branch_name
                        || !other.own_commits.contains(&candidate.tip)
                        || !other
                            .positions
                            .iter()
                            .any(|position| candidate.own_commits.contains(position))
                        || first_parent_lines
                            .get(other_name)
                            .is_some_and(|line| line.contains(&candidate.tip))
                    {
                        None
                    } else {
                        Some(*branch_name)
                    }
                })
            })
            .collect();
        candidates.retain(|branch_name, _| !merged.contains(branch_name));

        let mut nodes: BTreeMap<String, StackNode> = BTreeMap::new();
        let mut edges: Vec<StackEdge> = Vec::new();
        for (branch_name, candidate) in &candidates {
            nodes.insert(
                branch_name.to_string(),
                StackNode {
                    branch_name: branch_name.to_string(),
                    tip_oid: candidate.tip.to_string(),
                    provider_binding: None,
                },
            );
            let mut nearest = nearest_branch_parents(branch_name, candidate, &candidates);
            if nearest.is_empty() {
                edges.push(stack_edge(branch_name, trunk_branch, candidate.trunk_fork, true));
                continue;
            }
            let first_parent_line =
                self.own_commits(candidate.tip, trunk_tip, WalkLine::FirstParent)?;
            nearest.sort_by_key(|(parent, fork)| (!first_parent_line.contains(fork), *parent));
            for (position, (parent, fork)) in nearest.iter().enumerate() {
                edges.push(stack_edge(branch_name, parent, *fork, position == 0));
            }
        }
        self.connected_stacks(
            repository_identity,
            trunk_branch,
            LOCAL_DISCOVERY_SOURCE,
            StackProvenance::Native {},
            nodes,
            edges,
        )
    }

    pub fn discover_provider_stacks(
        &self,
        repository_identity: &str,
        trunk_branch: &str,
        links: &[ProviderBaseLink],
    ) -> Result<StackDiscovery, Error> {
        if links.len() > STACK_DISCOVERY_MAX_BRANCHES {
            return Err(rejected(StackRejection::TooManyNodes {
                count: links.len(),
                max: STACK_DISCOVERY_MAX_BRANCHES,
            }));
        }
        let Some(first_link) = links.first() else {
            return Ok(StackDiscovery { stacks: Vec::new(), rejected: Vec::new() });
        };
        let mut open_links_by_head: BTreeMap<&str, &ProviderBaseLink> = BTreeMap::new();
        for link in links {
            validated_branch_name(&link.head_branch)?;
            validated_branch_name(&link.binding.target_branch)?;
            validated_oid(&link.binding.last_seen_head_oid)?;
            let same_remote = link.binding.provider == first_link.binding.provider
                && link.binding.remote_repository_id == first_link.binding.remote_repository_id;
            if !same_remote {
                return Err(Error::Validation { reason: MIXED_REMOTE_REASON.to_string() });
            }
            if link.binding.state != ProviderRequestState::Open {
                continue;
            }
            if open_links_by_head.insert(link.head_branch.as_str(), link).is_some() {
                return Err(rejected(StackRejection::DuplicateBranchName {
                    branch_name: link.head_branch.clone(),
                }));
            }
        }

        let trunk_tip = self.branch_tip_oid(trunk_branch)?;
        let local_tips = self.local_branch_tips()?;
        let stackable: BTreeMap<&str, (&ProviderBaseLink, Oid)> = open_links_by_head
            .iter()
            .filter(|(head, _)| **head != trunk_branch)
            .filter_map(|(head, link)| local_tips.get(*head).map(|tip| (*head, (*link, *tip))))
            .collect();

        let mut parent_edges: BTreeMap<&str, StackEdge> = BTreeMap::new();
        for (head, (link, tip)) in &stackable {
            let base = link.binding.target_branch.as_str();
            let base_tip = if base == trunk_branch {
                Some(trunk_tip)
            } else {
                stackable.get(base).map(|(_, base_tip)| *base_tip)
            };
            let Some(base_tip) = base_tip else {
                continue;
            };
            let Some(fork) = self.fork_point(*tip, base_tip)? else {
                continue;
            };
            if self.own_commits(*tip, base_tip, WalkLine::AllParents)?.is_empty() {
                continue;
            }
            parent_edges.insert(head, stack_edge(head, base, fork, true));
        }

        let rooted = rooted_branches(trunk_branch, &parent_edges);
        let nodes: BTreeMap<String, StackNode> = stackable
            .iter()
            .filter(|(head, _)| rooted.contains(*head))
            .map(|(head, (link, tip))| {
                (
                    head.to_string(),
                    StackNode {
                        branch_name: head.to_string(),
                        tip_oid: tip.to_string(),
                        provider_binding: Some(link.binding.clone()),
                    },
                )
            })
            .collect();
        let edges: Vec<StackEdge> = parent_edges
            .into_iter()
            .filter(|(head, _)| rooted.contains(head))
            .map(|(_, edge)| edge)
            .collect();
        self.connected_stacks(
            repository_identity,
            trunk_branch,
            PROVIDER_DISCOVERY_SOURCE,
            StackProvenance::DiscoveredFromProvider { provider: first_link.binding.provider },
            nodes,
            edges,
        )
    }

    fn connected_stacks(
        &self,
        repository_identity: &str,
        trunk_branch: &str,
        source: &str,
        provenance: StackProvenance,
        nodes: BTreeMap<String, StackNode>,
        edges: Vec<StackEdge>,
    ) -> Result<StackDiscovery, Error> {
        let mut neighbours: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for edge in edges.iter().filter(|edge| edge.parent_branch != trunk_branch) {
            neighbours.entry(edge.child_branch.as_str()).or_default().push(&edge.parent_branch);
            neighbours.entry(edge.parent_branch.as_str()).or_default().push(&edge.child_branch);
        }
        let mut assigned: BTreeSet<&str> = BTreeSet::new();
        let mut discovery = StackDiscovery { stacks: Vec::new(), rejected: Vec::new() };
        for start in nodes.keys() {
            if !assigned.insert(start.as_str()) {
                continue;
            }
            let mut component: BTreeSet<&str> = BTreeSet::from([start.as_str()]);
            let mut frontier: Vec<&str> = vec![start.as_str()];
            while let Some(current) = frontier.pop() {
                for neighbour in neighbours.get(current).into_iter().flatten() {
                    if assigned.insert(neighbour) {
                        component.insert(neighbour);
                        frontier.push(neighbour);
                    }
                }
            }
            if component.len() < DISCOVERED_STACK_MIN_NODES {
                continue;
            }
            let candidate = Stack {
                id: discovered_stack_id(
                    repository_identity,
                    trunk_branch,
                    source,
                    &component,
                    &nodes,
                    &edges,
                ),
                repository_identity: repository_identity.to_string(),
                trunk_branch: trunk_branch.to_string(),
                display_name: None,
                schema_version: STACK_SCHEMA_VERSION,
                provenance: provenance.clone(),
                nodes: nodes
                    .values()
                    .filter(|node| component.contains(node.branch_name.as_str()))
                    .cloned()
                    .collect(),
                edges: edges
                    .iter()
                    .filter(|edge| component.contains(edge.child_branch.as_str()))
                    .cloned()
                    .collect(),
                native_chain_overrides: Vec::new(),
                frozen_branches: Vec::new(),
            };
            match validate_stack(&candidate, self) {
                Ok(validated) => discovery.stacks.push(validated.with_ordered_nodes()),
                Err(Error::Stack { reason }) => {
                    discovery.rejected.push(RejectedStackCandidate {
                        branch_names: component.iter().map(|name| name.to_string()).collect(),
                        reason,
                        trunk_fork_oids: candidate
                            .edges
                            .iter()
                            .filter(|edge| edge.parent_branch == trunk_branch)
                            .map(|edge| edge.fork_oid.clone())
                            .collect(),
                    });
                }
                Err(other) => return Err(other),
            }
        }
        Ok(discovery)
    }

    fn branch_tip_oid(&self, branch_name: &str) -> Result<Oid, Error> {
        validated_branch_name(branch_name)?;
        let ref_name = format!("{LOCAL_BRANCH_REF_PREFIX}{branch_name}");
        let reference = match self.repository.find_reference(&ref_name) {
            Ok(reference) => reference,
            Err(err) if err.code() == ErrorCode::NotFound => {
                return Err(Error::GitRefNotFound { operation: OPERATION, git_ref: ref_name });
            }
            Err(err) => return Err(git_err(OPERATION, err)),
        };
        Ok(reference.peel_to_commit().map_err(|err| git_err(OPERATION, err))?.id())
    }

    fn branch_positions(
        &self,
        branch_name: &str,
        tip: Oid,
    ) -> Result<(Vec<Oid>, BTreeSet<Oid>), Error> {
        let mut positions: Vec<Oid> = vec![tip];
        let mut committed_positions: BTreeSet<Oid> = BTreeSet::new();
        let reflog =
            match self.repository.reflog(&format!("{LOCAL_BRANCH_REF_PREFIX}{branch_name}")) {
                Ok(reflog) => Some(reflog),
                Err(error) if error.code() == ErrorCode::NotFound => None,
                Err(error) => return Err(git_err(OPERATION, error)),
            };
        let Some(reflog) = reflog else {
            return Ok((positions, committed_positions));
        };
        for entry in reflog.iter() {
            positions.push(entry.id_new());
            if !entry.id_old().is_zero() {
                committed_positions.insert(entry.id_new());
            }
        }
        Ok((positions, committed_positions))
    }

    fn local_branch_tips(&self) -> Result<BTreeMap<String, Oid>, Error> {
        let branches = self
            .repository
            .branches(Some(BranchType::Local))
            .map_err(|err| git_err(OPERATION, err))?;
        let mut tips: BTreeMap<String, Oid> = BTreeMap::new();
        for entry in branches {
            if tips.len() == STACK_DISCOVERY_MAX_BRANCHES {
                return Err(rejected(StackRejection::TooManyLocalBranches {
                    max: STACK_DISCOVERY_MAX_BRANCHES,
                }));
            }
            let (branch, _) = entry.map_err(|err| git_err(OPERATION, err))?;
            let name = branch
                .name()
                .map_err(|err| git_err(OPERATION, err))?
                .ok_or_else(|| Error::Validation { reason: NON_UTF8_BRANCH_REASON.to_string() })?
                .to_string();
            let tip = branch.get().peel_to_commit().map_err(|err| git_err(OPERATION, err))?.id();
            tips.insert(name, tip);
        }
        Ok(tips)
    }

    fn existing_commit(&self, oid: &str) -> Result<Oid, Error> {
        let oid = canonical_oid(oid, NON_CANONICAL_OID_REASON)?;
        Ok(self.repository.find_commit(oid).map_err(|err| git_err(OPERATION, err))?.id())
    }

    fn stored_commit(&self, oid: &str) -> Result<Option<Oid>, Error> {
        let oid = canonical_oid(oid, NON_CANONICAL_OID_REASON)?;
        match self.repository.find_commit(oid) {
            Ok(commit) => Ok(Some(commit.id())),
            Err(err) if err.code() == ErrorCode::NotFound => Ok(None),
            Err(err) => Err(git_err(OPERATION, err)),
        }
    }

    fn commit_parents(&self, oid: Oid) -> Result<Vec<Oid>, Error> {
        let commit = self.repository.find_commit(oid).map_err(|err| git_err(OPERATION, err))?;
        Ok(commit.parent_ids().collect())
    }

    fn fork_point(&self, one: Oid, two: Oid) -> Result<Option<Oid>, Error> {
        match self.repository.merge_base(one, two) {
            Ok(oid) => Ok(Some(oid)),
            Err(err) if err.code() == ErrorCode::NotFound => Ok(None),
            Err(err) => Err(git_err(OPERATION, err)),
        }
    }

    fn own_commits(
        &self,
        tip: Oid,
        trunk_tip: Oid,
        line: WalkLine,
    ) -> Result<BTreeSet<Oid>, Error> {
        let mut commits: BTreeSet<Oid> = BTreeSet::new();
        self.bounded_walk(tip, &[trunk_tip], line, |visited| {
            commits.insert(visited);
            false
        })?;
        Ok(commits)
    }

    fn bounded_walk(
        &self,
        tip: Oid,
        hidden: &[Oid],
        line: WalkLine,
        mut found: impl FnMut(Oid) -> bool,
    ) -> Result<bool, Error> {
        let mut walk = self.repository.revwalk().map_err(|err| git_err(OPERATION, err))?;
        if line == WalkLine::FirstParent {
            walk.simplify_first_parent().map_err(|err| git_err(OPERATION, err))?;
        }
        walk.push(tip).map_err(|err| git_err(OPERATION, err))?;
        for hidden_oid in hidden {
            walk.hide(*hidden_oid).map_err(|err| git_err(OPERATION, err))?;
        }
        for (visited_count, visited) in walk.enumerate() {
            if visited_count == self.max_walk_commits {
                return Err(rejected(StackRejection::AncestryWalkBoundExceeded {
                    descendant_oid: tip.to_string(),
                    max_commits: self.max_walk_commits,
                }));
            }
            if found(visited.map_err(|err| git_err(OPERATION, err))?) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}

fn branch_fork_in<'a>(
    parent_name: &'a str,
    parent: &LocalCandidate,
    child: &LocalCandidate,
) -> Option<(&'a str, Oid)> {
    if parent.tip == child.tip {
        return None;
    }
    if child.own_commits.contains(&parent.tip) {
        return Some((parent_name, parent.tip));
    }
    parent
        .positions
        .iter()
        .copied()
        .find(|position| {
            *position != child.tip
                && child.own_commits.contains(position)
                && !child.positions.contains(position)
                && !child.committed_positions.contains(position)
        })
        .map(|fork| (parent_name, fork))
}

fn nearest_branch_parents<'a>(
    branch_name: &str,
    candidate: &LocalCandidate,
    candidates: &BTreeMap<&'a str, LocalCandidate>,
) -> Vec<(&'a str, Oid)> {
    let ancestors: Vec<(&'a str, Oid)> = candidates
        .iter()
        .filter(|(other_name, _)| **other_name != branch_name)
        .filter_map(|(other_name, other)| branch_fork_in(other_name, other, candidate))
        .collect();
    let mut parents_by_fork: BTreeMap<Oid, Vec<&'a str>> = BTreeMap::new();
    for (parent, fork) in &ancestors {
        let shadowed = ancestors.iter().any(|(other_name, other_fork)| {
            other_fork != fork
                && candidates.get(other_name).is_some_and(|other| other.own_commits.contains(fork))
        });
        if !shadowed {
            parents_by_fork.entry(*fork).or_default().push(*parent);
        }
    }
    parents_by_fork
        .into_iter()
        .filter_map(|(fork, parents)| {
            let current: Vec<&str> = parents
                .iter()
                .copied()
                .filter(|parent| {
                    candidates.get(parent).is_some_and(|candidate| candidate.tip == fork)
                })
                .collect();
            let chosen = match current.as_slice() {
                [parent] => Some(*parent),
                [] => match parents.as_slice() {
                    [parent] => Some(*parent),
                    _ => None,
                },
                _ => None,
            };
            chosen.map(|parent| (parent, fork))
        })
        .collect()
}

fn rooted_branches<'a>(
    trunk_branch: &str,
    parent_edges: &BTreeMap<&'a str, StackEdge>,
) -> BTreeSet<&'a str> {
    parent_edges
        .keys()
        .copied()
        .filter(|head| {
            let mut current: &str = head;
            for _ in 0..=parent_edges.len() {
                let Some(edge) = parent_edges.get(current) else {
                    return false;
                };
                if edge.parent_branch == trunk_branch {
                    return true;
                }
                current = edge.parent_branch.as_str();
            }
            false
        })
        .collect()
}

fn stack_edge(child: &str, parent: &str, fork: Oid, primary: bool) -> StackEdge {
    StackEdge {
        child_branch: child.to_string(),
        parent_branch: parent.to_string(),
        fork_oid: fork.to_string(),
        primary,
    }
}

fn discovered_stack_id(
    repository_identity: &str,
    trunk_branch: &str,
    source: &str,
    component: &BTreeSet<&str>,
    nodes: &BTreeMap<String, StackNode>,
    edges: &[StackEdge],
) -> StackId {
    let mut hasher = Sha256::new();
    for field in [source, repository_identity, trunk_branch] {
        hasher.update(field.as_bytes());
        hasher.update(STACK_ID_FIELD_SEPARATOR);
    }
    for node in nodes.values().filter(|node| component.contains(node.branch_name.as_str())) {
        hasher.update(node.branch_name.as_bytes());
        hasher.update(STACK_ID_FIELD_SEPARATOR);
        hasher.update(node.tip_oid.as_bytes());
        hasher.update(STACK_ID_FIELD_SEPARATOR);
    }
    let mut component_edges: Vec<&StackEdge> =
        edges.iter().filter(|edge| component.contains(edge.child_branch.as_str())).collect();
    component_edges.sort_by(|left, right| {
        (&left.child_branch, &left.parent_branch, &left.fork_oid, left.primary).cmp(&(
            &right.child_branch,
            &right.parent_branch,
            &right.fork_oid,
            right.primary,
        ))
    });
    for edge in component_edges {
        for field in [&edge.child_branch, &edge.parent_branch, &edge.fork_oid] {
            hasher.update(field.as_bytes());
            hasher.update(STACK_ID_FIELD_SEPARATOR);
        }
        hasher.update([u8::from(edge.primary)]);
        hasher.update(STACK_ID_FIELD_SEPARATOR);
    }
    let digest: String = hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    StackId::new(format!("{DISCOVERED_STACK_ID_PREFIX}{digest}"))
}
