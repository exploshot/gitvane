use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::io::{ErrorKind, Read};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use git2::{ObjectType, Oid, Repository};
use shared_errors::Error;
use shared_types::{CommitNode, GraphPageRef, GraphSeedFilter, Signature};

use crate::repository::{git_err, open_captured_repository, open_repository};
use crate::{
    branch_integration::REF_PREFIX,
    ref_prefixes::{LOCAL_BRANCH_REF_PREFIX, REMOTE_BRANCH_REF_PREFIX},
};

pub const MAX_COMMIT_GRAPH_NODES: usize = 5_000;
pub const INITIAL_COMMIT_GRAPH_NODES: usize = 256;
const MAX_GRAPH_SEED_TIPS: usize = 10_000;
const MAX_GRAPH_REFERENCE_BYTES: usize = 4096;
const FIND_COMMIT_OPERATION: &str = "find_commit";
const FIND_WORKTREE_OPERATION: &str = "find_worktree";
const CHECK_WORKTREE_PRUNABLE_OPERATION: &str = "check_worktree_prunable";
const CHECK_WORKTREE_PATH_OPERATION: &str = "check_worktree_path";
const LIST_WORKTREES_OPERATION: &str = "list_worktrees";
const RESOLVE_REFERENCE_TIP_OPERATION: &str = "resolve_ref_tip";
const COMMIT_METADATA_OPERATION: &str = "commit_metadata";
const COMMIT_SUMMARY_FIELD: &str = "summary";
const WORKTREE_HEAD_OPERATION: &str = "worktree_head";
const WORKTREE_GITLINK_FILENAME: &str = ".git";
const VIEW_COUNT_DETAIL: &str = "seed view count differs from the requested filters";
const WORKTREE_HEAD_FILENAME: &str = "HEAD";
const SYMBOLIC_HEAD_PREFIX: &str = "ref: ";
const WORKTREE_GITDIR_PREFIX: &str = "gitdir: ";
const WORKTREE_ADMIN_DIRECTORY: &str = "worktrees";
const WORKTREE_NAME_OPERATION: &str = "worktree_name";
const WORKTREE_OPEN_OPERATION: &str = "open_worktree";
const REFERENCE_NAME_OPERATION: &str = "reference_name";
const REPOSITORY_ID_OPERATION: &str = "repository_id";
const COMMIT_WINDOW_ORDER_OPERATION: &str = "commit_window_order";
const CHILD_COUNT_UNDERFLOW_DETAIL: &str = "commit window child count underflowed";
const ORDER_COVERAGE_DETAIL: &str = "commit window order did not cover every collected node";
const ORDER_SLOT_DETAIL: &str = "commit window order visited a collected node twice";
const HEAD_REF_NAME: &str = "HEAD";
const EMPTY_FILTER_DETAIL: &str =
    "Graph filter selects no commit references. Clear the filter to restore history.";
const INVALID_FILTER_DETAIL: &str =
    "Graph filter contains invalid references or exceeds the reference budget.";
const TAG_REF_PREFIX: &str = "refs/tags/";
const UNNAMED_SEED_PREFIX: &str = "unnamed:";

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
    head_ref_name: Option<String>,
    shallow: HashSet<String>,
    seed_filter: Option<GraphSeedFilter>,
}

impl CommitGraphRefSnapshot {
    pub fn seed_filter(&self) -> Option<&GraphSeedFilter> {
        self.seed_filter.as_ref()
    }

    pub fn repository_id(&self) -> &str {
        &self.repository_id
    }

    pub fn tips(&self) -> &[CommitGraphSeedTip] {
        &self.tips
    }

    pub fn head_ref_name(&self) -> Option<&str> {
        self.head_ref_name.as_deref()
    }

    pub fn graph_refs(&self) -> Vec<GraphPageRef> {
        let head_target = self
            .tips
            .iter()
            .find(|tip| tip.name() == HEAD_REF_NAME)
            .map(CommitGraphSeedTip::target_oid);
        self.tips
            .iter()
            .filter(|tip| {
                tip.name().starts_with(LOCAL_BRANCH_REF_PREFIX)
                    || tip.name().starts_with(REMOTE_BRANCH_REF_PREFIX)
                    || tip.name().starts_with(TAG_REF_PREFIX)
            })
            .map(|tip| GraphPageRef {
                full_name: tip.name().to_owned(),
                target_sha: tip.target_oid().to_owned(),
                is_head: self.head_ref_name() == Some(tip.name())
                    && head_target == Some(tip.target_oid()),
            })
            .collect()
    }

    pub fn shallow_boundaries(&self) -> impl Iterator<Item = &str> {
        self.shallow.iter().map(String::as_str)
    }
}

pub fn get_commit_graph(repo_path: &str) -> Result<Vec<CommitNode>, Error> {
    let snapshot = capture_commit_graph_refs(repo_path)?;
    get_commit_graph_from_snapshot(&snapshot)
}

#[derive(Debug)]
pub struct CommitGraphBuild {
    pub nodes: Vec<CommitNode>,
    pub new_nodes: Vec<CommitNode>,
}

pub fn get_commit_graph_from_snapshot(
    snapshot: &CommitGraphRefSnapshot,
) -> Result<Vec<CommitNode>, Error> {
    Ok(get_commit_graph_from_snapshot_with_cache(snapshot, Vec::new())?.nodes)
}

pub fn get_commit_graph_from_snapshot_with_cache(
    snapshot: &CommitGraphRefSnapshot,
    cached_nodes: Vec<CommitNode>,
) -> Result<CommitGraphBuild, Error> {
    graph_window(snapshot, cached_nodes, MAX_COMMIT_GRAPH_NODES)
}

pub fn get_initial_commit_graph_from_snapshot_with_cache(
    snapshot: &CommitGraphRefSnapshot,
    cached_nodes: Vec<CommitNode>,
) -> Result<CommitGraphBuild, Error> {
    graph_window(snapshot, cached_nodes, INITIAL_COMMIT_GRAPH_NODES)
}

fn graph_window(
    snapshot: &CommitGraphRefSnapshot,
    cached_nodes: Vec<CommitNode>,
    limit: usize,
) -> Result<CommitGraphBuild, Error> {
    let repo = open_captured_repository(snapshot.repository_id(), REPOSITORY_ID_OPERATION)?;
    let mut cached = HashMap::new();
    for node in cached_nodes {
        crate::validation::parse_repository_oid(&repo, &node.sha)
            .map_err(|error| git_err(FIND_COMMIT_OPERATION, error))?;
        if cached.insert(node.sha.clone(), node).is_some() {
            return Err(Error::Validation {
                reason: "commit cache returned a duplicate object".to_string(),
            });
        }
    }
    let mut frontier = CommitFrontier::seeded(&repo, snapshot, &cached)?;
    let mut window = Vec::new();
    let mut new_nodes = Vec::new();
    while window.len() < limit {
        let Some(oid) = frontier.pop() else { break };
        let node = match cached.get(&oid.to_string()) {
            Some(node) if !node.parents.is_empty() => node.clone(),
            known => {
                let node = commit_node(&repo, oid)?;
                if known.is_none_or(|known| known.parents != node.parents) {
                    new_nodes.push(node.clone());
                }
                node
            }
        };
        frontier.offer_parents(&repo, &node, &cached)?;
        window.push(node);
    }
    Ok(CommitGraphBuild { nodes: order_commit_window(window)?, new_nodes })
}

pub(crate) struct CommitFrontier {
    visited: HashSet<Oid>,
    heap: BinaryHeap<FrontierEntry>,
    shallow: HashSet<String>,
}

impl CommitFrontier {
    pub(crate) fn seeded(
        repo: &Repository,
        snapshot: &CommitGraphRefSnapshot,
        cached: &HashMap<String, CommitNode>,
    ) -> Result<Self, Error> {
        let mut frontier = Self {
            visited: HashSet::new(),
            heap: BinaryHeap::new(),
            shallow: snapshot.shallow.clone(),
        };
        for tip in snapshot.tips() {
            let oid = crate::validation::parse_repository_oid(repo, tip.target_oid())
                .map_err(|error| git_err(RESOLVE_REFERENCE_TIP_OPERATION, error))?;
            frontier.offer(repo, oid, cached)?;
        }
        Ok(frontier)
    }

    pub(crate) fn pop(&mut self) -> Option<Oid> {
        self.heap.pop().map(|entry| entry.oid)
    }

    pub(crate) fn offer_parents(
        &mut self,
        repo: &Repository,
        node: &CommitNode,
        cached: &HashMap<String, CommitNode>,
    ) -> Result<(), Error> {
        if self.shallow.contains(&node.sha) {
            return Ok(());
        }
        for parent_sha in &node.parents {
            let parent_oid = crate::validation::parse_repository_oid(repo, parent_sha)
                .map_err(|error| git_err(FIND_COMMIT_OPERATION, error))?;
            self.offer(repo, parent_oid, cached)?;
        }
        Ok(())
    }

    fn offer(
        &mut self,
        repo: &Repository,
        oid: Oid,
        cached: &HashMap<String, CommitNode>,
    ) -> Result<(), Error> {
        if !self.visited.insert(oid) {
            return Ok(());
        }
        let timestamp = match cached.get(&oid.to_string()) {
            Some(node) => node.committer.timestamp,
            None => repo
                .find_commit(oid)
                .map_err(|error| git_err(FIND_COMMIT_OPERATION, error))?
                .committer()
                .when()
                .seconds(),
        };
        self.heap.push(FrontierEntry { timestamp, sha: oid.to_string(), oid });
        Ok(())
    }
}

fn shallow_boundaries(repo: &Repository) -> Result<HashSet<String>, Error> {
    if !repo.is_shallow() {
        return Ok(HashSet::new());
    }
    let common = if repo.is_worktree() {
        let path = repo.path().join("commondir");
        let value = std::fs::read_to_string(&path).map_err(|error| Error::Repo {
            operation: "graph_shallow_boundary",
            path: Some(path),
            detail: error.to_string(),
        })?;
        repo.path().join(value.trim_end_matches(['\r', '\n']))
    } else {
        repo.path().to_path_buf()
    };
    let path = common.join("shallow");
    let oid_hex_len = crate::validation::repository_oid_hex_len(repo)
        .map_err(|error| git_err("graph_shallow_boundary", error))?;
    let limit = MAX_GRAPH_SEED_TIPS * (oid_hex_len + 1);
    let mut text = String::new();
    std::fs::File::open(&path)
        .and_then(|file| file.take((limit + 1) as u64).read_to_string(&mut text))
        .map_err(|error| Error::Repo {
            operation: "graph_shallow_boundary",
            path: Some(path),
            detail: error.to_string(),
        })?;
    if text.len() > limit {
        return Err(Error::Validation {
            reason: "shallow boundaries exceed the graph budget".to_string(),
        });
    }
    text.lines()
        .map(|line| {
            crate::validation::parse_repository_oid(repo, line)
                .map(|oid| oid.to_string())
                .map_err(|error| git_err("graph_shallow_boundary", error))
        })
        .collect()
}

struct FrontierEntry {
    timestamp: i64,
    sha: String,
    oid: Oid,
}

impl PartialEq for FrontierEntry {
    fn eq(&self, other: &Self) -> bool {
        self.timestamp == other.timestamp && self.sha == other.sha
    }
}

impl Eq for FrontierEntry {}

impl PartialOrd for FrontierEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for FrontierEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        self.timestamp.cmp(&other.timestamp).then_with(|| self.sha.cmp(&other.sha))
    }
}

fn order_error(detail: &str) -> Error {
    Error::Git { operation: COMMIT_WINDOW_ORDER_OPERATION, detail: detail.to_string() }
}

pub(crate) fn order_commit_window(window: Vec<CommitNode>) -> Result<Vec<CommitNode>, Error> {
    let order = topological_window_order(&window)?;
    apply_window_order(window, &order)
}

fn topological_window_order(window: &[CommitNode]) -> Result<Vec<usize>, Error> {
    let index_by_sha: HashMap<&str, usize> =
        window.iter().enumerate().map(|(index, node)| (node.sha.as_str(), index)).collect();

    let mut child_counts = vec![0usize; window.len()];
    for node in window {
        for parent_sha in &node.parents {
            let Some(parent_index) = index_by_sha.get(parent_sha.as_str()).copied() else {
                continue;
            };
            let count =
                child_counts.get_mut(parent_index).ok_or_else(|| order_error(ORDER_SLOT_DETAIL))?;
            *count = count.checked_add(1).ok_or_else(|| order_error(ORDER_SLOT_DETAIL))?;
        }
    }

    let mut ready: BinaryHeap<(i64, &str, usize)> = window
        .iter()
        .enumerate()
        .filter(|(index, _)| child_counts.get(*index).copied() == Some(0))
        .map(|(index, node)| (node.committer.timestamp, node.sha.as_str(), index))
        .collect();

    let mut order = Vec::with_capacity(window.len());
    while let Some((_, _, index)) = ready.pop() {
        let node = window.get(index).ok_or_else(|| order_error(ORDER_SLOT_DETAIL))?;
        for parent_sha in &node.parents {
            let Some(parent_index) = index_by_sha.get(parent_sha.as_str()).copied() else {
                continue;
            };
            let count =
                child_counts.get_mut(parent_index).ok_or_else(|| order_error(ORDER_SLOT_DETAIL))?;
            let remaining = count.checked_sub(1).ok_or_else(|| Error::Git {
                operation: COMMIT_WINDOW_ORDER_OPERATION,
                detail: CHILD_COUNT_UNDERFLOW_DETAIL.to_string(),
            })?;
            *count = remaining;
            if remaining == 0 {
                let parent =
                    window.get(parent_index).ok_or_else(|| order_error(ORDER_SLOT_DETAIL))?;
                ready.push((parent.committer.timestamp, parent.sha.as_str(), parent_index));
            }
        }
        order.push(index);
    }

    if order.len() != window.len() {
        return Err(Error::Git {
            operation: COMMIT_WINDOW_ORDER_OPERATION,
            detail: ORDER_COVERAGE_DETAIL.to_string(),
        });
    }
    Ok(order)
}

fn apply_window_order(window: Vec<CommitNode>, order: &[usize]) -> Result<Vec<CommitNode>, Error> {
    let mut slots: Vec<Option<CommitNode>> = window.into_iter().map(Some).collect();
    let mut ordered = Vec::with_capacity(slots.len());
    for index in order {
        let node = slots.get_mut(*index).and_then(Option::take).ok_or_else(|| Error::Git {
            operation: COMMIT_WINDOW_ORDER_OPERATION,
            detail: ORDER_SLOT_DETAIL.to_string(),
        })?;
        ordered.push(node);
    }
    Ok(ordered)
}

const UNBOUNDED_REFERENCE_SCAN: usize = usize::MAX;

pub fn capture_commit_graph_refs(repo_path: &str) -> Result<CommitGraphRefSnapshot, Error> {
    capture_commit_graph_refs_filtered(repo_path, None)
}

pub fn capture_commit_graph_refs_bounded(
    repo_path: &str,
    reference_limit: usize,
) -> Result<CommitGraphRefSnapshot, Error> {
    capture_commit_graph_refs_internal(repo_path, None, reference_limit)
}

pub fn capture_commit_graph_refs_filtered(
    repo_path: &str,
    seed_filter: Option<&GraphSeedFilter>,
) -> Result<CommitGraphRefSnapshot, Error> {
    capture_commit_graph_refs_internal(repo_path, seed_filter, UNBOUNDED_REFERENCE_SCAN)
}

fn capture_commit_graph_refs_internal(
    repo_path: &str,
    seed_filter: Option<&GraphSeedFilter>,
    reference_limit: usize,
) -> Result<CommitGraphRefSnapshot, Error> {
    let [snapshot] = capture_ref_views(repo_path, [seed_filter], reference_limit)?;
    Ok(snapshot)
}

pub(crate) fn capture_unfiltered_and_selected_refs(
    repo_path: &str,
    seed_filter: Option<&GraphSeedFilter>,
) -> Result<(CommitGraphRefSnapshot, CommitGraphRefSnapshot), Error> {
    if seed_filter.is_none() {
        let all = capture_commit_graph_refs(repo_path)?;
        return Ok((all.clone(), all));
    }
    let filters = [None, seed_filter];
    let [all, selected] = capture_ref_views(repo_path, filters, UNBOUNDED_REFERENCE_SCAN)?;
    Ok((all, selected))
}

fn capture_ref_views<const N: usize>(
    repo_path: &str,
    filters: [Option<&GraphSeedFilter>; N],
    reference_limit: usize,
) -> Result<[CommitGraphRefSnapshot; N], Error> {
    for filter in filters {
        validate_seed_filter(filter)?;
    }
    let repo = open_repository(repo_path)?;
    let own = OWN_TIPS.with_borrow(Clone::clone);
    let views = collect_seed_tip_views(&repo, &filters, &own, reference_limit)?;
    let snapshots = views
        .into_iter()
        .zip(filters)
        .map(|(tips, filter)| {
            let tips = tips
                .into_iter()
                .map(|seed_tip| CommitGraphSeedTip {
                    name: seed_tip.name,
                    target_oid: seed_tip.target_oid.to_string(),
                })
                .collect();
            snapshot_from_repo(&repo, tips, filter.cloned())
        })
        .collect::<Result<Vec<_>, Error>>()?;
    snapshots.try_into().map_err(|_| Error::Validation { reason: VIEW_COUNT_DETAIL.to_string() })
}

pub fn capture_commit_graph_refs_for_log(
    repo_path: &str,
    positive_refs: &[String],
    has_hidden_refs: bool,
) -> Result<CommitGraphRefSnapshot, Error> {
    capture_log_refs(repo_path, positive_refs, has_hidden_refs, true)
}

pub(crate) fn capture_commit_graph_refs_for_log_resume(
    repo_path: &str,
    positive_refs: &[String],
    has_hidden_refs: bool,
) -> Result<CommitGraphRefSnapshot, Error> {
    capture_log_refs(repo_path, positive_refs, has_hidden_refs, false)
}

fn capture_log_refs(
    repo_path: &str,
    positive_refs: &[String],
    has_hidden_refs: bool,
    require_objects: bool,
) -> Result<CommitGraphRefSnapshot, Error> {
    if positive_refs.is_empty() && !has_hidden_refs {
        let repo = open_repository(repo_path)?;
        if let Some((own, _)) = crate::own_head::held(&repo)? {
            let seed = |oid: Oid| CommitGraphSeedTip {
                name: HEAD_REF_NAME.to_owned(),
                target_oid: oid.to_string(),
            };
            return snapshot_from_repo(&repo, own.map(seed).into_iter().collect(), None);
        }
        let head = match repo.head() {
            Ok(head) => head,
            Err(error) if error.code() == git2::ErrorCode::UnbornBranch => {
                return snapshot_from_repo(&repo, Vec::new(), None);
            }
            Err(error) => return Err(git_err(FIND_COMMIT_OPERATION, error)),
        };
        let target = if require_objects {
            head.peel_to_commit().map_err(|error| git_err(FIND_COMMIT_OPERATION, error))?.id()
        } else {
            head.target().ok_or_else(|| Error::Git {
                operation: FIND_COMMIT_OPERATION,
                detail: "HEAD has no direct commit target".to_owned(),
            })?
        };
        return snapshot_from_repo(
            &repo,
            vec![CommitGraphSeedTip { name: "HEAD".to_owned(), target_oid: target.to_string() }],
            None,
        );
    }
    if positive_refs.len() > MAX_GRAPH_SEED_TIPS {
        return Err(Error::Validation { reason: INVALID_FILTER_DETAIL.to_string() });
    }
    let repo = open_repository(repo_path)?;
    let mut tips = Vec::with_capacity(positive_refs.len());
    for revision in positive_refs {
        if !is_full_oid(revision) {
            return Err(Error::Validation { reason: INVALID_FILTER_DETAIL.to_string() });
        }
        let oid = crate::validation::parse_repository_oid(&repo, revision)
            .map_err(|_| Error::Validation { reason: INVALID_FILTER_DETAIL.to_string() })?;
        if require_objects {
            repo.find_commit(oid).map_err(|error| git_err(FIND_COMMIT_OPERATION, error))?;
        }
        tips.push(CommitGraphSeedTip { name: revision.clone(), target_oid: oid.to_string() });
    }
    tips.sort_unstable_by(|left, right| {
        (&left.name, &left.target_oid).cmp(&(&right.name, &right.target_oid))
    });
    tips.dedup();
    snapshot_from_repo(&repo, tips, None)
}

fn snapshot_from_repo(
    repo: &Repository,
    tips: Vec<CommitGraphSeedTip>,
    seed_filter: Option<GraphSeedFilter>,
) -> Result<CommitGraphRefSnapshot, Error> {
    let head_ref_name = match repo.find_reference(HEAD_REF_NAME) {
        _ if crate::own_head::is_borrowed(repo) => None,
        Ok(head) => head
            .symbolic_target()
            .map_err(|error| git_err(REFERENCE_NAME_OPERATION, error))?
            .map(str::to_owned),
        Err(error) if error.code() == git2::ErrorCode::NotFound => None,
        Err(error) => return Err(git_err(REFERENCE_NAME_OPERATION, error)),
    };
    let repository_id = repo.path().to_str().map(str::to_string).ok_or_else(|| Error::Git {
        operation: REPOSITORY_ID_OPERATION,
        detail: "repository path is not UTF-8".to_string(),
    })?;
    Ok(CommitGraphRefSnapshot {
        repository_id,
        tips,
        head_ref_name,
        shallow: shallow_boundaries(repo)?,
        seed_filter,
    })
}

#[derive(Clone, Debug, Default)]
pub struct OwnTips {
    pub branches: Option<Vec<(String, String)>>,
    pub unnamed: Vec<String>,
}

thread_local! {
    static OWN_TIPS: RefCell<OwnTips> = const {
        RefCell::new(OwnTips { branches: None, unnamed: Vec::new() })
    };
}

struct RestoreOwnTips(OwnTips);

impl Drop for RestoreOwnTips {
    fn drop(&mut self) {
        OWN_TIPS.set(std::mem::take(&mut self.0));
    }
}

pub fn with_own_tips<T>(tips: OwnTips, run: impl FnOnce() -> T) -> T {
    let _restore = RestoreOwnTips(OWN_TIPS.replace(tips));
    run()
}

struct SeedTip {
    name: String,
    target_oid: Oid,
}

fn validate_seed_filter(filter: Option<&GraphSeedFilter>) -> Result<(), Error> {
    let Some(filter) = filter else {
        return Ok(());
    };
    if filter.hidden_refs.len() > MAX_GRAPH_SEED_TIPS
        || filter.hidden_refs.iter().any(|name| !is_full_oid(name) && !is_full_ref(name))
        || filter.solo_ref.as_ref().is_some_and(|name| !is_full_oid(name) && !is_full_ref(name))
    {
        return Err(Error::Validation { reason: INVALID_FILTER_DETAIL.to_string() });
    }
    Ok(())
}

fn is_full_ref(value: &str) -> bool {
    value.len() <= MAX_GRAPH_REFERENCE_BYTES
        && value.starts_with(REF_PREFIX)
        && git2::Reference::is_valid_name(value)
}

fn is_full_oid(value: &str) -> bool {
    crate::validation::is_canonical_oid(value)
}

struct SeedSelection<'a> {
    hidden: HashSet<&'a str>,
    solo: Option<&'a str>,
}

impl SeedSelection<'_> {
    fn includes(&self, name: &str, resolved_name: &str) -> bool {
        match self.solo {
            Some(solo) => name == solo || resolved_name == solo,
            None => !self.hidden.contains(name) && !self.hidden.contains(resolved_name),
        }
    }
}

fn solo_oid_seed(repo: &Repository, revision: &str) -> Result<Vec<SeedTip>, Error> {
    let target_oid = crate::validation::parse_repository_oid(repo, revision)
        .map_err(|_| Error::Validation { reason: INVALID_FILTER_DETAIL.to_string() })?;
    repo.find_commit(target_oid).map_err(|error| match error.code() {
        git2::ErrorCode::NotFound => Error::RevisionNotFound { revision: revision.to_string() },
        _ => git_err(FIND_COMMIT_OPERATION, error),
    })?;
    Ok(vec![SeedTip { name: revision.to_string(), target_oid }])
}

fn collect_seed_tip_views(
    repo: &Repository,
    filters: &[Option<&GraphSeedFilter>],
    own: &OwnTips,
    reference_limit: usize,
) -> Result<Vec<Vec<SeedTip>>, Error> {
    let mut views = filters.iter().map(|_| Vec::new()).collect::<Vec<_>>();
    let mut selections = Vec::with_capacity(filters.len());
    for (view, filter) in views.iter_mut().zip(filters) {
        match filter.and_then(|filter| filter.solo_ref.as_deref()).filter(|rev| is_full_oid(rev)) {
            Some(revision) => {
                *view = solo_oid_seed(repo, revision)?;
                selections.push(None);
            }
            None => selections.push(Some(SeedSelection {
                hidden: filter
                    .iter()
                    .flat_map(|filter| filter.hidden_refs.iter().map(String::as_str))
                    .collect(),
                solo: filter.and_then(|filter| filter.solo_ref.as_deref()),
            })),
        }
    }
    if selections.iter().any(Option::is_some) {
        let mut sink = SeedSink { views: &mut views, selections: &selections };
        let commit = |id: &String| {
            crate::validation::parse_repository_oid(repo, id)
                .map_err(|error| git_err(FIND_COMMIT_OPERATION, error))
        };
        match &own.branches {
            Some(branches) => {
                for (name, id) in branches {
                    sink.collect_commit(name, name, commit(id)?)?;
                }
            }
            None if crate::own_head::is_borrowed(repo) => {}
            None => collect_repository_head_seed(repo, HEAD_REF_NAME, &mut sink, "head")?,
        }

        let references = repo.references().map_err(|err| git_err("references", err))?;
        let mut counted = 0usize;
        for reference_result in references {
            let reference = reference_result.map_err(|err| git_err("reference", err))?;
            if crate::ref_ledger::is_recovery_ref_bytes(reference.name_bytes()) {
                continue;
            }
            if counted >= reference_limit {
                break;
            }
            counted += 1;
            let branch = reference.is_branch() && own.branches.is_none();
            if branch || reference.is_remote() || reference.is_tag() {
                let name =
                    reference.name().map_err(|err| git_err(REFERENCE_NAME_OPERATION, err))?;
                let resolved = reference
                    .resolve()
                    .map_err(|error| git_err(RESOLVE_REFERENCE_TIP_OPERATION, error))?;
                let resolved_name =
                    resolved.name().map_err(|error| git_err(REFERENCE_NAME_OPERATION, error))?;
                sink.collect(repo, &reference, name, name, resolved_name)?;
            }
        }
        collect_worktree_head_seeds(repo, &mut sink)?;
        for head in &own.unnamed {
            let name = format!("{UNNAMED_SEED_PREFIX}{head}");
            sink.collect_commit(&name, &name, commit(head)?)?;
        }
    }
    for (view, (filter, selection)) in views.iter_mut().zip(filters.iter().zip(&selections)) {
        if selection.is_none() {
            continue;
        }
        if let Some(filter) = filter {
            let hidden_oids: HashSet<&str> = filter
                .hidden_refs
                .iter()
                .filter(|value| is_full_oid(value))
                .map(String::as_str)
                .collect();
            view.retain(|tip| !hidden_oids.contains(tip.target_oid.to_string().as_str()));
        }
        if filter.is_some() && view.is_empty() {
            return Err(Error::Validation { reason: EMPTY_FILTER_DETAIL.to_string() });
        }
        view.sort_unstable_by(|left, right| {
            (&left.name, left.target_oid).cmp(&(&right.name, right.target_oid))
        });
    }
    Ok(views)
}

struct SeedSink<'views, 'selection> {
    views: &'views mut [Vec<SeedTip>],
    selections: &'views [Option<SeedSelection<'selection>>],
}

impl SeedSink<'_, '_> {
    fn collect(
        &mut self,
        repo: &Repository,
        reference: &git2::Reference<'_>,
        seed_name: &str,
        match_name: &str,
        match_resolved: &str,
    ) -> Result<(), Error> {
        for (view, selection) in self.views.iter_mut().zip(self.selections) {
            if selection.as_ref().is_some_and(|sel| sel.includes(match_name, match_resolved)) {
                collect_reference_seed(repo, reference, seed_name, view)?;
            }
        }
        Ok(())
    }

    fn collect_commit(&mut self, seed_name: &str, match_name: &str, oid: Oid) -> Result<(), Error> {
        for (view, selection) in self.views.iter_mut().zip(self.selections) {
            if selection.as_ref().is_some_and(|sel| sel.includes(match_name, match_name)) {
                push_seed_tip(view, seed_name, oid)?;
            }
        }
        Ok(())
    }
}

fn collect_worktree_head_seeds(
    repo: &Repository,
    sink: &mut SeedSink<'_, '_>,
) -> Result<(), Error> {
    let worktree_names = repo.worktrees().map_err(|err| git_err(LIST_WORKTREES_OPERATION, err))?;
    for worktree_name in worktree_names.iter() {
        let worktree_name = worktree_name.map_err(|err| git_err(WORKTREE_NAME_OPERATION, err))?;
        if crate::worktrees::admin_worktree_access_denied(repo, worktree_name)? {
            continue;
        }
        let worktree = repo
            .find_worktree(worktree_name)
            .map_err(|err| git_err(FIND_WORKTREE_OPERATION, err))?;
        let gitlink_path = worktree.path().join(WORKTREE_GITLINK_FILENAME);
        if crate::worktrees::linked_worktree_access_denied(repo, &worktree)?
            || !worktree_gitlink_matches(repo, worktree_name, &gitlink_path)?
            || worktree
                .is_prunable(None)
                .map_err(|err| git_err(CHECK_WORKTREE_PRUNABLE_OPERATION, err))?
        {
            continue;
        }
        let seed_name = format!("worktree:{worktree_name}:{HEAD_REF_NAME}");
        if worktree_head_seed(repo, worktree_name, &seed_name, sink)? {
            continue;
        }
        let worktree_repo =
            crate::repository::open_repository_from_worktree(&worktree, WORKTREE_OPEN_OPERATION)?;
        collect_repository_head_seed(&worktree_repo, &seed_name, sink, WORKTREE_HEAD_OPERATION)?;
    }
    Ok(())
}

fn worktree_head_seed(
    repo: &Repository,
    worktree_name: &str,
    seed_name: &str,
    sink: &mut SeedSink<'_, '_>,
) -> Result<bool, Error> {
    let head_path = repo
        .commondir()
        .join(WORKTREE_ADMIN_DIRECTORY)
        .join(worktree_name)
        .join(WORKTREE_HEAD_FILENAME);
    let contents = std::fs::read_to_string(&head_path).map_err(|error| Error::Repo {
        operation: WORKTREE_HEAD_OPERATION,
        path: Some(head_path.clone()),
        detail: error.to_string(),
    })?;
    let contents = contents.trim_end();
    if let Some(target) = contents.strip_prefix(SYMBOLIC_HEAD_PREFIX) {
        if !target.starts_with(LOCAL_BRANCH_REF_PREFIX) {
            return Ok(false);
        }
        let resolved = match repo.find_reference(target).and_then(|reference| reference.resolve()) {
            Ok(resolved) => resolved,
            Err(error) if error.code() == git2::ErrorCode::NotFound => return Ok(true),
            Err(error) => return Err(git_err(WORKTREE_HEAD_OPERATION, error)),
        };
        let name = resolved.name().map_err(|error| git_err(REFERENCE_NAME_OPERATION, error))?;
        sink.collect(repo, &resolved, seed_name, name, name)?;
        return Ok(true);
    }
    let oid_hex_len = crate::validation::repository_oid_hex_len(repo)
        .map_err(|err| git_err(RESOLVE_REFERENCE_TIP_OPERATION, err))?;
    if contents.len() != oid_hex_len {
        return Ok(false);
    }
    let Ok(oid) = crate::validation::parse_repository_oid(repo, contents) else {
        return Ok(false);
    };
    let database = repo.odb().map_err(|err| git_err(RESOLVE_REFERENCE_TIP_OPERATION, err))?;
    match database.read_header(oid) {
        Ok((_, ObjectType::Commit)) => {
            sink.collect_commit(seed_name, HEAD_REF_NAME, oid)?;
            Ok(true)
        }
        _ => Ok(false),
    }
}

fn worktree_gitlink_matches(
    repo: &Repository,
    worktree_name: &str,
    gitlink_path: &Path,
) -> Result<bool, Error> {
    let denied_or_err = |error: std::io::Error| -> Result<bool, Error> {
        match error.kind() {
            ErrorKind::PermissionDenied => Ok(false),
            _ => Err(Error::Repo {
                operation: CHECK_WORKTREE_PATH_OPERATION,
                path: Some(gitlink_path.to_path_buf()),
                detail: error.to_string(),
            }),
        }
    };
    let metadata = match std::fs::metadata(gitlink_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return denied_or_err(error),
    };
    if !metadata.is_file() {
        return Ok(false);
    }
    let contents = match std::fs::read(gitlink_path) {
        Ok(contents) => contents,
        Err(error) => return denied_or_err(error),
    };
    let mut end = contents.len();
    while end > 0 && (contents[end - 1] == b'\n' || contents[end - 1] == b'\r') {
        end -= 1;
    }
    let Some(target) = contents[..end].strip_prefix(WORKTREE_GITDIR_PREFIX.as_bytes()) else {
        return Ok(false);
    };
    if target.is_empty() {
        return Ok(false);
    }
    let expected =
        match repo.commondir().join(WORKTREE_ADMIN_DIRECTORY).join(worktree_name).canonicalize() {
            Ok(expected) => expected,
            Err(error) => return denied_or_err(error),
        };
    let target = Path::new(std::ffi::OsStr::from_bytes(target));
    let target = if target.is_absolute() {
        target.to_path_buf()
    } else {
        worktree_path_parent(gitlink_path)?.join(target)
    };
    match target.canonicalize() {
        Ok(actual) => Ok(actual == expected),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
        Err(error) if error.kind() == ErrorKind::PermissionDenied => Ok(false),
        Err(error) => Err(Error::Repo {
            operation: CHECK_WORKTREE_PATH_OPERATION,
            path: Some(target),
            detail: error.to_string(),
        }),
    }
}

fn worktree_path_parent(gitlink_path: &Path) -> Result<&Path, Error> {
    gitlink_path.parent().ok_or_else(|| Error::Repo {
        operation: CHECK_WORKTREE_PATH_OPERATION,
        path: Some(gitlink_path.to_path_buf()),
        detail: "worktree gitlink has no parent directory".to_string(),
    })
}

fn collect_repository_head_seed(
    repo: &Repository,
    seed_name: &str,
    sink: &mut SeedSink<'_, '_>,
    operation: &'static str,
) -> Result<(), Error> {
    match repo.head() {
        Ok(head) => {
            let name = head.name().map_err(|error| git_err(REFERENCE_NAME_OPERATION, error))?;
            sink.collect(repo, &head, seed_name, name, name)
        }
        Err(err) if err.code() == git2::ErrorCode::UnbornBranch => Ok(()),
        Err(err) => Err(git_err(operation, err)),
    }
}

fn collect_reference_seed(
    repo: &Repository,
    reference: &git2::Reference<'_>,
    name: &str,
    seed_tips: &mut Vec<SeedTip>,
) -> Result<(), Error> {
    let resolved =
        reference.resolve().map_err(|err| git_err(RESOLVE_REFERENCE_TIP_OPERATION, err))?;
    let target = resolved.target().ok_or_else(|| Error::Git {
        operation: RESOLVE_REFERENCE_TIP_OPERATION,
        detail: "resolved reference has no object target".to_string(),
    })?;
    let database = repo.odb().map_err(|err| git_err(RESOLVE_REFERENCE_TIP_OPERATION, err))?;
    let (_, kind) = database.read_header(target).map_err(|err| Error::Git {
        operation: RESOLVE_REFERENCE_TIP_OPERATION,
        detail: format!("{name}: {}", err.message()),
    })?;
    // Snapshot headers; materialization validates commit payloads.
    let oid = match kind {
        ObjectType::Commit => target,
        ObjectType::Tag => {
            let peeled = reference
                .peel(ObjectType::Any)
                .map_err(|err| git_err(RESOLVE_REFERENCE_TIP_OPERATION, err))?;
            if peeled.kind() != Some(ObjectType::Commit) {
                return Ok(());
            }
            peeled.id()
        }
        ObjectType::Any | ObjectType::Blob | ObjectType::Tree => return Ok(()),
    };
    push_seed_tip(seed_tips, name, oid)
}

fn push_seed_tip(seed_tips: &mut Vec<SeedTip>, name: &str, oid: Oid) -> Result<(), Error> {
    if seed_tips.len() >= MAX_GRAPH_SEED_TIPS || name.len() > MAX_GRAPH_REFERENCE_BYTES {
        return Err(Error::Validation {
            reason: "repository exceeds the graph reference budget".to_string(),
        });
    }
    seed_tips.push(SeedTip { name: name.to_string(), target_oid: oid });
    Ok(())
}

pub(crate) fn commit_node(repo: &Repository, oid: Oid) -> Result<CommitNode, Error> {
    let commit = repo.find_commit(oid).map_err(|err| git_err(FIND_COMMIT_OPERATION, err))?;
    commit_node_from(&commit)
}

pub(crate) fn commit_node_from(commit: &git2::Commit<'_>) -> Result<CommitNode, Error> {
    let oid = commit.id();
    let parent_oids: Vec<Oid> = commit.parent_ids().collect();
    let parents = parent_oids.iter().map(Oid::to_string).collect();
    let author = signature(&commit.author())?;
    let committer = signature(&commit.committer())?;

    let summary = required_commit_metadata(
        commit.summary().map_err(|err| git_err(COMMIT_METADATA_OPERATION, err))?,
        COMMIT_SUMMARY_FIELD,
    )?;
    let body =
        commit.body().map_err(|err| git_err(COMMIT_METADATA_OPERATION, err))?.map(str::to_string);

    let node = CommitNode { sha: oid.to_string(), parents, author, committer, summary, body };
    Ok(node)
}

fn signature(sig: &git2::Signature) -> Result<Signature, Error> {
    let name = sig.name().map_err(|err| git_err(COMMIT_METADATA_OPERATION, err))?.to_string();
    let email = sig.email().map_err(|err| git_err(COMMIT_METADATA_OPERATION, err))?.to_string();
    let when = sig.when();

    Ok(Signature { name, email, timestamp: when.seconds(), offset_minutes: when.offset_minutes() })
}

fn required_commit_metadata(value: Option<&str>, field: &'static str) -> Result<String, Error> {
    value.map(str::to_string).ok_or_else(|| Error::Git {
        operation: COMMIT_METADATA_OPERATION,
        detail: format!("commit {field} is missing"),
    })
}
