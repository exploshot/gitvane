use std::collections::{BinaryHeap, HashMap, HashSet};

use git2::{ObjectType, Oid, Repository};
use shared_errors::{Error, HistoryIndexRetry};
use shared_types::{CommitNode, GraphSeedFilter};

use crate::commit_graph::capture_unfiltered_and_selected_refs;
use crate::commit_graph::{commit_node, commit_node_from};
use crate::repository::{git_err, open_captured_repository};
use crate::{CommitGraphRefSnapshot, capture_commit_graph_refs_filtered};

const OPERATION: &str = "stream_commit_history";
const ID_VERSION: &str = "gitvane-history-kahn-v1";
const MAX_BATCH_NODES: usize = 10_000;
const MAX_NODE_JSON_BYTES: usize = 1024 * 1024;
const MAX_BATCH_BYTES: usize = 8 * 1024 * 1024;
const INVALID_BATCH: &str = "history batch size is outside the allowed range";
const INVALID_ORDER: &str = "history topology could not be ordered completely";
const INVALID_COMMITTER: &str = "history commit has an invalid committer timestamp";
const UNDATED_TIMESTAMP: i64 = 0;
const OVERSIZED_COMMIT: &str = "history commit exceeds the bounded batch payload";
const MAX_TIP_REACHABILITY_CHECKS: usize = 4_096;
const MAX_REF_CAPTURE_ATTEMPTS: usize = 4;
const FIRST_WINDOW_ROWS: usize = 600;
const PREVIEW_WINDOW_ROWS: usize = 120;
const REPLACE_REFS_GLOB: &str = "refs/replace/*";
const STARTUP_TARGET: &str = "gitvane::startup";
const STREAM_OPENED_EVENT: &str = "history_stream_opened";
const PREFIX_BUILT_EVENT: &str = "history_prefix_built";
const MILLIS_PER_SECOND: f64 = 1000.0;

#[derive(Debug, Clone)]
pub struct CommitHistorySnapshot {
    selected: CommitGraphRefSnapshot,
    all_refs: CommitGraphRefSnapshot,
    identity: String,
}
impl CommitHistorySnapshot {
    pub fn identity(&self) -> &str {
        &self.identity
    }
    pub fn repository_id(&self) -> &str {
        self.selected.repository_id()
    }
    pub fn refs(&self) -> &CommitGraphRefSnapshot {
        &self.selected
    }
}

pub fn cached_history_matches(
    snapshot: &CommitHistorySnapshot,
    cached_nodes: &[CommitNode],
    previous_members: &HashSet<String>,
) -> bool {
    let nodes =
        cached_nodes.iter().map(|node| (node.sha.as_str(), node)).collect::<HashMap<_, _>>();
    let shallow = snapshot.selected.shallow_boundaries().collect::<HashSet<_>>();
    let mut pending =
        snapshot.selected.tips().iter().map(|tip| tip.target_oid()).collect::<Vec<_>>();
    let mut reachable = HashSet::new();
    while let Some(oid) = pending.pop() {
        if !reachable.insert(oid) {
            continue;
        }
        let Some(node) = nodes.get(oid) else {
            return false;
        };
        if !shallow.contains(oid) {
            pending.extend(node.parents.iter().map(String::as_str));
        }
    }
    reachable.len() == previous_members.len()
        && reachable.into_iter().all(|oid| previous_members.contains(oid))
}

pub fn preserved_tip_history(
    snapshot: &CommitHistorySnapshot,
    previous_tips: &[String],
    previous_shallow: &[String],
) -> Result<bool, Error> {
    let current_shallow = snapshot.selected.shallow_boundaries().collect::<HashSet<_>>();
    if current_shallow.len() != previous_shallow.len()
        || previous_shallow.iter().any(|oid| !current_shallow.contains(oid.as_str()))
    {
        return Ok(false);
    }
    let old = previous_tips
        .iter()
        .map(|oid| crate::validation::parse_oid(oid).map_err(|error| git_err(OPERATION, error)))
        .collect::<Result<HashSet<_>, _>>()?;
    let current = snapshot
        .selected
        .tips()
        .iter()
        .map(|tip| {
            crate::validation::parse_oid(tip.target_oid())
                .map_err(|error| git_err(OPERATION, error))
        })
        .collect::<Result<HashSet<_>, _>>()?;
    if !current.is_subset(&old) {
        return Ok(false);
    }
    if !current_shallow.is_empty() && current != old {
        return Ok(false);
    }
    let repository = open_captured_repository(snapshot.repository_id(), OPERATION)?;
    let mut checks = 0;
    let head = snapshot
        .selected
        .tips()
        .iter()
        .find(|tip| tip.name() == "HEAD")
        .map(|tip| {
            crate::validation::parse_repository_oid(&repository, tip.target_oid())
                .map_err(|error| git_err(OPERATION, error))
        })
        .transpose()?;
    for removed in old.difference(&current) {
        checks += 1;
        if checks > MAX_TIP_REACHABILITY_CHECKS {
            return Ok(false);
        }
        if let Some(head) = head
            && repository
                .graph_descendant_of(head, *removed)
                .map_err(|error| git_err(OPERATION, error))?
        {
            continue;
        }
        let mut reachable = false;
        for tip in &current {
            if Some(*tip) == head {
                continue;
            }
            checks += 1;
            if checks > MAX_TIP_REACHABILITY_CHECKS {
                return Ok(false);
            }
            if repository
                .graph_descendant_of(*tip, *removed)
                .map_err(|error| git_err(OPERATION, error))?
            {
                reachable = true;
                break;
            }
        }
        if !reachable {
            return Ok(false);
        }
    }
    Ok(true)
}

pub fn capture_commit_history_snapshot<F>(
    repo_path: &str,
    filter: Option<&GraphSeedFilter>,
    checkpoint: F,
) -> Result<CommitHistorySnapshot, Error>
where
    F: FnMut() -> Result<(), Error>,
{
    capture_commit_history_snapshot_trusting(repo_path, filter, |_, _| Ok(false), checkpoint)
}

pub fn capture_commit_history_snapshot_trusting<T, F>(
    repo_path: &str,
    filter: Option<&GraphSeedFilter>,
    mut already_stable: T,
    mut checkpoint: F,
) -> Result<CommitHistorySnapshot, Error>
where
    T: FnMut(&str, &str) -> Result<bool, Error>,
    F: FnMut() -> Result<(), Error>,
{
    for attempt in 0..MAX_REF_CAPTURE_ATTEMPTS {
        checkpoint()?;
        let (before, selected) = capture_unfiltered_and_selected_refs(repo_path, filter)?;
        let before_tips =
            before.tips().iter().map(|tip| (tip.name(), tip.target_oid())).collect::<HashSet<_>>();
        let selected_drifted = selected.tips().iter().any(|tip| {
            !before_tips.contains(&(tip.name(), tip.target_oid()))
                && !filter.and_then(|value| value.solo_ref.as_deref()).is_some_and(|solo| {
                    crate::validation::is_canonical_oid(solo)
                        && tip.name() == solo
                        && tip.target_oid() == solo
                })
        });
        let identity = snapshot_identity(&before, &selected, filter)?;
        if !selected_drifted && already_stable(selected.repository_id(), &identity)? {
            checkpoint()?;
            return Ok(CommitHistorySnapshot { selected, all_refs: before, identity });
        }
        checkpoint()?;
        let after = capture_commit_graph_refs_filtered(repo_path, None)?;
        if before != after || selected_drifted {
            if attempt + 1 == MAX_REF_CAPTURE_ATTEMPTS {
                return Err(Error::HistoryIndexRetry {
                    reason: HistoryIndexRetry::ReferencesChanged,
                });
            }
            continue;
        }
        checkpoint()?;
        return Ok(CommitHistorySnapshot { selected, all_refs: before, identity });
    }
    Err(Error::HistoryIndexRetry { reason: HistoryIndexRetry::ReferencesChanged })
}

fn snapshot_identity(
    before: &CommitGraphRefSnapshot,
    selected: &CommitGraphRefSnapshot,
    filter: Option<&GraphSeedFilter>,
) -> Result<String, Error> {
    let mut shallow = selected.shallow_boundaries().collect::<Vec<_>>();
    shallow.sort_unstable();
    let mut hidden =
        filter.map(|filter| filter.hidden_refs.clone()).into_iter().flatten().collect::<Vec<_>>();
    hidden.sort_unstable();
    hidden.dedup();
    let all_tips =
        before.tips().iter().map(|tip| (tip.name(), tip.target_oid())).collect::<Vec<_>>();
    let selected_tips =
        selected.tips().iter().map(|tip| (tip.name(), tip.target_oid())).collect::<Vec<_>>();
    let encoded = serde_json::to_vec(&(
        ID_VERSION,
        selected.repository_id(),
        all_tips,
        selected_tips,
        before.head_ref_name(),
        shallow,
        hidden,
        filter.and_then(|filter| filter.solo_ref.as_deref()),
    ))
    .map_err(|error| invalid(&error.to_string()))?;
    Ok(Oid::hash_object(ObjectType::Blob, &encoded)
        .map_err(|error| git_err(OPERATION, error))?
        .to_string())
}

const FIRST_PARENT_OPERATION: &str = "stream_first_parent_history";
const MAX_PIN_REF_BYTES: usize = 1024;

impl CommitHistorySnapshot {
    pub fn bound_pin_tip(&self, full_name: &str, expected_tip: &str) -> Result<Oid, Error> {
        if full_name.len() > MAX_PIN_REF_BYTES
            || !full_name.starts_with("refs/")
            || !git2::Reference::is_valid_name(full_name)
        {
            return Err(invalid("invalid pinned reference name"));
        }
        let expected = crate::validation::parse_oid(expected_tip)
            .map_err(|_| invalid("invalid pinned commit OID"))?;
        if expected.to_string() != expected_tip {
            return Err(invalid("pinned commit OID is not canonical"));
        }
        let tip = self
            .all_refs
            .tips()
            .iter()
            .find(|tip| tip.name() == full_name)
            .ok_or_else(|| invalid("pinned reference is absent from captured history"))?;
        if tip.target_oid() != expected_tip {
            return Err(invalid("pinned reference does not match captured commit"));
        }
        Ok(expected)
    }
}

pub fn stream_first_parent_history<C, E>(
    snapshot: &CommitHistorySnapshot,
    full_name: &str,
    expected_tip: &str,
    mut checkpoint: C,
    mut emit: E,
) -> Result<u64, Error>
where
    C: FnMut() -> Result<(), Error>,
    E: FnMut(Oid) -> Result<(), Error>,
{
    checkpoint()?;
    let mut current = snapshot.bound_pin_tip(full_name, expected_tip)?;
    let repo = open_captured_repository(snapshot.repository_id(), FIRST_PARENT_OPERATION)?;
    let shallow = snapshot
        .all_refs
        .shallow_boundaries()
        .map(|oid| crate::validation::parse_repository_oid(&repo, oid))
        .collect::<Result<HashSet<_>, _>>()
        .map_err(|error| git_err(FIRST_PARENT_OPERATION, error))?;
    checkpoint()?;
    let odb = repo.odb().map_err(|error| git_err(FIRST_PARENT_OPERATION, error))?;
    let mut count = 0u64;
    loop {
        checkpoint()?;
        let (bytes, kind) =
            odb.read_header(current).map_err(|error| git_err(FIRST_PARENT_OPERATION, error))?;
        if kind != ObjectType::Commit || bytes > MAX_BATCH_BYTES {
            return Err(invalid(OVERSIZED_COMMIT));
        }
        checkpoint()?;
        let object = odb.read(current).map_err(|error| git_err(FIRST_PARENT_OPERATION, error))?;
        if object.kind() != ObjectType::Commit || object.data().len() > MAX_BATCH_BYTES {
            return Err(invalid(OVERSIZED_COMMIT));
        }
        let parents = parents_from_bytes(&repo, object.data())?;
        checkpoint()?;
        emit(current)?;
        count = count.checked_add(1).ok_or_else(|| invalid("first-parent population overflow"))?;
        checkpoint()?;
        if shallow.contains(&current) {
            break;
        }
        match parents.first() {
            Some(parent) => current = *parent,
            None => break,
        }
    }
    checkpoint()?;
    Ok(count)
}

struct Metadata {
    timestamp: Option<i64>,
    children: usize,
    expected_parents: Option<Oid>,
}

fn contains_metadata(metadata: &HashMap<Oid, Metadata>, sha: &str) -> Result<bool, Error> {
    let oid = crate::validation::parse_oid(sha).map_err(|error| git_err(OPERATION, error))?;
    Ok(metadata.contains_key(&oid))
}

pub fn stream_commit_history<C, E>(
    snapshot: &CommitHistorySnapshot,
    batch_size: usize,
    checkpoint: C,
    emit: E,
) -> Result<u64, Error>
where
    C: FnMut() -> Result<(), Error>,
    E: FnMut(u64, &[CommitNode]) -> Result<(), Error>,
{
    stream_commit_history_with_progress(snapshot, batch_size, checkpoint, |_| Ok(()), emit)
}

pub fn stream_commit_history_with_progress<C, P, E>(
    snapshot: &CommitHistorySnapshot,
    batch_size: usize,
    checkpoint: C,
    population_ready: P,
    mut emit: E,
) -> Result<u64, Error>
where
    C: FnMut() -> Result<(), Error>,
    P: FnMut(u64) -> Result<(), Error>,
    E: FnMut(u64, &[CommitNode]) -> Result<(), Error>,
{
    stream_commit_history_with_membership(
        snapshot,
        batch_size,
        checkpoint,
        population_ready,
        |start, nodes, _| emit(start, nodes),
    )
}

pub fn stream_commit_history_with_membership<C, P, E>(
    snapshot: &CommitHistorySnapshot,
    batch_size: usize,
    checkpoint: C,
    population_ready: P,
    emit: E,
) -> Result<u64, Error>
where
    C: FnMut() -> Result<(), Error>,
    P: FnMut(u64) -> Result<(), Error>,
    E: FnMut(u64, &[CommitNode], &dyn Fn(&str) -> Result<bool, Error>) -> Result<(), Error>,
{
    stream_commit_history_inner(
        snapshot,
        batch_size,
        checkpoint,
        population_ready,
        None,
        None,
        emit,
    )
}

pub fn stream_commit_history_from_cache<C, P, M, E>(
    snapshot: &CommitHistorySnapshot,
    cached_nodes: &[CommitNode],
    batch_size: usize,
    checkpoint: C,
    population_ready: P,
    mut membership_ready: M,
    emit: E,
) -> Result<u64, Error>
where
    C: FnMut() -> Result<(), Error>,
    P: FnMut(u64) -> Result<(), Error>,
    M: FnMut(HashSet<String>) -> Result<(), Error>,
    E: FnMut(u64, &[CommitNode], &dyn Fn(&str) -> Result<bool, Error>) -> Result<(), Error>,
{
    stream_commit_history_inner(
        snapshot,
        batch_size,
        checkpoint,
        population_ready,
        Some(&mut membership_ready),
        Some(cached_nodes),
        emit,
    )
}

pub fn stream_commit_history_with_membership_ready<C, P, M, E>(
    snapshot: &CommitHistorySnapshot,
    batch_size: usize,
    checkpoint: C,
    population_ready: P,
    mut membership_ready: M,
    emit: E,
) -> Result<u64, Error>
where
    C: FnMut() -> Result<(), Error>,
    P: FnMut(u64) -> Result<(), Error>,
    M: FnMut(HashSet<String>) -> Result<(), Error>,
    E: FnMut(u64, &[CommitNode], &dyn Fn(&str) -> Result<bool, Error>) -> Result<(), Error>,
{
    stream_commit_history_inner(
        snapshot,
        batch_size,
        checkpoint,
        population_ready,
        Some(&mut membership_ready),
        None,
        emit,
    )
}

fn stream_commit_history_inner<C, P, E>(
    snapshot: &CommitHistorySnapshot,
    batch_size: usize,
    mut checkpoint: C,
    mut population_ready: P,
    mut membership_ready: Option<&mut dyn FnMut(HashSet<String>) -> Result<(), Error>>,
    cached_nodes: Option<&[CommitNode]>,
    mut emit: E,
) -> Result<u64, Error>
where
    C: FnMut() -> Result<(), Error>,
    P: FnMut(u64) -> Result<(), Error>,
    E: FnMut(u64, &[CommitNode], &dyn Fn(&str) -> Result<bool, Error>) -> Result<(), Error>,
{
    if batch_size == 0 || batch_size > MAX_BATCH_NODES {
        return Err(invalid(INVALID_BATCH));
    }
    let cached_nodes = cached_nodes.filter(|nodes| !nodes.is_empty());
    let opening = std::time::Instant::now();
    checkpoint()?;
    let repository = open_captured_repository(snapshot.repository_id(), OPERATION)?;
    let odb = repository.odb().map_err(|error| git_err(OPERATION, error))?;
    let shallow = snapshot
        .selected
        .shallow_boundaries()
        .map(|oid| crate::validation::parse_repository_oid(&repository, oid))
        .collect::<Result<HashSet<_>, _>>()
        .map_err(|error| git_err(OPERATION, error))?;
    let mut pending = snapshot
        .selected
        .tips()
        .iter()
        .map(|tip| crate::validation::parse_repository_oid(&repository, tip.target_oid()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| git_err(OPERATION, error))?;
    tracing::event!(
        target: STARTUP_TARGET,
        tracing::Level::INFO,
        event = STREAM_OPENED_EVENT,
        elapsed_ms = opening.elapsed().as_secs_f64() * MILLIS_PER_SECOND,
    );
    let prefix = match cached_nodes {
        Some(_) => Vec::new(),
        None => first_window(&repository, &pending, !shallow.is_empty(), &mut checkpoint)?,
    };
    if !prefix.is_empty() {
        checkpoint()?;
        emit(0, &prefix, &|_| Ok(true))?;
    }
    let (mut metadata, mut node_cache) = if let Some(cached_nodes) = cached_nodes {
        cached_metadata(&repository, &pending, &shallow, cached_nodes, &mut checkpoint)?
    } else {
        let metadata = match accelerated_metadata(
            &repository,
            &pending,
            !shallow.is_empty(),
            &mut checkpoint,
        )? {
            Some(metadata) => metadata,
            None => {
                let mut metadata = HashMap::<Oid, Metadata>::new();
                let mut boundary_parents = Vec::new();
                while let Some(oid) = pending.pop() {
                    checkpoint()?;
                    if metadata.get(&oid).is_some_and(|entry| entry.timestamp.is_some()) {
                        continue;
                    }
                    let (bytes, kind) =
                        odb.read_header(oid).map_err(|error| git_err(OPERATION, error))?;
                    if kind != ObjectType::Commit || bytes > MAX_BATCH_BYTES {
                        return Err(invalid(OVERSIZED_COMMIT));
                    }
                    let object = odb.read(oid).map_err(|error| git_err(OPERATION, error))?;
                    let timestamp = immutable_timestamp(object.data())?;
                    let entry = metadata.entry(oid).or_insert(Metadata {
                        timestamp: None,
                        children: 0,
                        expected_parents: None,
                    });
                    entry.timestamp = Some(timestamp);
                    for parent in parents_from_bytes(&repository, object.data())? {
                        if shallow.contains(&oid) {
                            boundary_parents.push(parent);
                            continue;
                        }
                        let entry = metadata.entry(parent).or_insert(Metadata {
                            timestamp: None,
                            children: 0,
                            expected_parents: None,
                        });
                        entry.children =
                            entry.children.checked_add(1).ok_or_else(|| invalid(INVALID_ORDER))?;
                        if entry.timestamp.is_none() {
                            pending.push(parent);
                        }
                    }
                }
                for parent in boundary_parents {
                    checkpoint()?;
                    if let Some(entry) = metadata.get_mut(&parent) {
                        entry.children =
                            entry.children.checked_add(1).ok_or_else(|| invalid(INVALID_ORDER))?;
                    }
                }
                metadata
            }
        };
        (metadata, HashMap::new())
    };
    let population = metadata.len();
    checkpoint()?;
    if let Some(ready) = membership_ready.as_mut() {
        ready(metadata.keys().map(Oid::to_string).collect())?;
    }
    population_ready(population as u64)?;
    let mut popped = HashSet::with_capacity(prefix.len());
    for node in &prefix {
        checkpoint()?;
        let oid = crate::validation::parse_repository_oid(&repository, &node.sha)
            .map_err(|error| git_err(OPERATION, error))?;
        if metadata.get(&oid).ok_or_else(|| invalid(INVALID_ORDER))?.children != 0 {
            return Err(invalid(INVALID_ORDER));
        }
        popped.insert(oid);
        for parent in &node.parents {
            let parent = crate::validation::parse_repository_oid(&repository, parent)
                .map_err(|error| git_err(OPERATION, error))?;
            let entry = metadata.get_mut(&parent).ok_or_else(|| invalid(INVALID_ORDER))?;
            entry.children = entry.children.checked_sub(1).ok_or_else(|| invalid(INVALID_ORDER))?;
        }
    }
    let mut ready = BinaryHeap::new();
    for (oid, entry) in &metadata {
        checkpoint()?;
        let timestamp = entry.timestamp.ok_or_else(|| invalid(INVALID_ORDER))?;
        if entry.children == 0 && !popped.contains(oid) {
            ready.push((timestamp, *oid));
        }
    }
    let mut batch = Vec::with_capacity(batch_size);
    let mut batch_bytes = 0usize;
    let mut emitted = prefix.len() as u64;
    while let Some((_, oid)) = ready.pop() {
        checkpoint()?;
        let node = match node_cache.remove(&oid) {
            Some(node) => node,
            None => {
                let mut node = commit_node(&repository, oid)?;
                let object = odb.read(oid).map_err(|error| git_err(OPERATION, error))?;
                if object.kind() != ObjectType::Commit || object.data().len() > MAX_BATCH_BYTES {
                    return Err(invalid(OVERSIZED_COMMIT));
                }
                let parents = parents_from_bytes(&repository, object.data())?;
                #[cfg(unix)]
                if let Some(entry) = metadata.get(&oid)
                    && let Some(expected) = entry.expected_parents
                {
                    crate::history_topology::validate_object(
                        oid,
                        object.data(),
                        immutable_timestamp(object.data())?,
                        &parents,
                        entry.timestamp,
                        expected,
                    )?;
                }
                node.parents = parents.iter().map(Oid::to_string).collect();
                node
            }
        };
        let encoded_size =
            serde_json::to_vec(&node).map_err(|error| invalid(&error.to_string()))?.len();
        if encoded_size > MAX_NODE_JSON_BYTES {
            return Err(invalid(OVERSIZED_COMMIT));
        }
        if !batch.is_empty()
            && (batch.len() == batch_size || batch_bytes + encoded_size > MAX_BATCH_BYTES)
        {
            checkpoint()?;
            let contains = |sha: &str| contains_metadata(&metadata, sha);
            emit(emitted, &batch, &contains)?;
            emitted =
                emitted.checked_add(batch.len() as u64).ok_or_else(|| invalid(INVALID_ORDER))?;
            batch.clear();
            batch_bytes = 0;
            checkpoint()?;
        }
        for parent in &node.parents {
            let parent = crate::validation::parse_repository_oid(&repository, parent)
                .map_err(|error| git_err(OPERATION, error))?;
            if let Some(entry) = metadata.get_mut(&parent) {
                entry.children =
                    entry.children.checked_sub(1).ok_or_else(|| invalid(INVALID_ORDER))?;
                if entry.children == 0 {
                    ready.push((entry.timestamp.ok_or_else(|| invalid(INVALID_ORDER))?, parent));
                }
            }
        }
        batch_bytes += encoded_size;
        batch.push(node);
    }
    checkpoint()?;
    if !batch.is_empty() {
        let contains = |sha: &str| contains_metadata(&metadata, sha);
        emit(emitted, &batch, &contains)?;
        emitted = emitted.checked_add(batch.len() as u64).ok_or_else(|| invalid(INVALID_ORDER))?;
    }
    if emitted != population as u64 {
        return Err(invalid(INVALID_ORDER));
    }
    checkpoint()?;
    Ok(emitted)
}

type MetadataByOid = HashMap<Oid, Metadata>;
type NodesByOid = HashMap<Oid, CommitNode>;

fn cached_metadata<C>(
    repository: &Repository,
    tips: &[Oid],
    shallow: &HashSet<Oid>,
    cached_nodes: &[CommitNode],
    checkpoint: &mut C,
) -> Result<(MetadataByOid, NodesByOid), Error>
where
    C: FnMut() -> Result<(), Error>,
{
    let mut cached = HashMap::with_capacity(cached_nodes.len());
    for node in cached_nodes {
        let oid = crate::validation::parse_repository_oid(repository, &node.sha)
            .map_err(|error| git_err(OPERATION, error))?;
        if oid.to_string() != node.sha || cached.insert(oid, node).is_some() {
            return Err(invalid("cached history has duplicate or invalid commit identity"));
        }
    }
    let odb = repository.odb().map_err(|error| git_err(OPERATION, error))?;
    let mut pending = tips.to_vec();
    let mut metadata = HashMap::<Oid, Metadata>::new();
    let mut nodes = HashMap::new();
    let mut boundary_parents = Vec::new();
    while let Some(oid) = pending.pop() {
        checkpoint()?;
        if metadata.get(&oid).is_some_and(|entry| entry.timestamp.is_some()) {
            continue;
        }
        let (node, timestamp) = match cached.get(&oid) {
            Some(node) => ((**node).clone(), node.committer.timestamp),
            None => {
                let (bytes, kind) =
                    odb.read_header(oid).map_err(|error| git_err(OPERATION, error))?;
                if kind != ObjectType::Commit || bytes > MAX_BATCH_BYTES {
                    return Err(invalid(OVERSIZED_COMMIT));
                }
                let object = odb.read(oid).map_err(|error| git_err(OPERATION, error))?;
                if object.kind() != ObjectType::Commit || object.data().len() > MAX_BATCH_BYTES {
                    return Err(invalid(OVERSIZED_COMMIT));
                }
                let timestamp = immutable_timestamp(object.data())?;
                let node = commit_node(repository, oid)?;
                (node, timestamp)
            }
        };
        metadata
            .entry(oid)
            .or_insert(Metadata { timestamp: None, children: 0, expected_parents: None })
            .timestamp = Some(timestamp);
        for parent in &node.parents {
            let parent = crate::validation::parse_repository_oid(repository, parent)
                .map_err(|error| git_err(OPERATION, error))?;
            if shallow.contains(&oid) {
                boundary_parents.push(parent);
                continue;
            }
            let entry = metadata.entry(parent).or_insert(Metadata {
                timestamp: None,
                children: 0,
                expected_parents: None,
            });
            entry.children = entry.children.checked_add(1).ok_or_else(|| invalid(INVALID_ORDER))?;
            if entry.timestamp.is_none() {
                pending.push(parent);
            }
        }
        nodes.insert(oid, node);
    }
    for parent in boundary_parents {
        checkpoint()?;
        if let Some(entry) = metadata.get_mut(&parent) {
            entry.children = entry.children.checked_add(1).ok_or_else(|| invalid(INVALID_ORDER))?;
        }
    }
    Ok((metadata, nodes))
}

const PREVIEW_OPERATION: &str = "capture_first_window_preview";

pub fn capture_first_window_preview(
    repo_path: &str,
    seed_filter: Option<&GraphSeedFilter>,
) -> Result<(Vec<CommitNode>, Vec<shared_types::GraphPageRef>), Error> {
    let snapshot = capture_commit_graph_refs_filtered(repo_path, seed_filter)?;
    let repository = open_captured_repository(snapshot.repository_id(), PREVIEW_OPERATION)?;
    let tips = snapshot
        .tips()
        .iter()
        .map(|tip| crate::validation::parse_repository_oid(&repository, tip.target_oid()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| git_err(PREVIEW_OPERATION, error))?;
    let shallow = snapshot.shallow_boundaries().next().is_some();
    if shallow
        || repository
            .references_glob(REPLACE_REFS_GLOB)
            .map_err(|error| git_err(PREVIEW_OPERATION, error))?
            .next()
            .is_some()
    {
        return Ok((Vec::new(), snapshot.graph_refs()));
    }
    let mut queued = HashSet::with_capacity(PREVIEW_WINDOW_ROWS);
    let mut frontier = BinaryHeap::new();
    let mut pending = HashMap::new();
    for tip in &tips {
        enqueue_preview_commit(&repository, *tip, &mut queued, &mut frontier, &mut pending)?;
    }
    let mut emitted = HashSet::with_capacity(PREVIEW_WINDOW_ROWS);
    let mut nodes = Vec::with_capacity(PREVIEW_WINDOW_ROWS);
    while nodes.len() < PREVIEW_WINDOW_ROWS {
        let Some((_, oid)) = frontier.pop() else { break };
        let commit = pending.remove(&oid).ok_or_else(|| invalid(INVALID_ORDER))?;
        let parent_ids = commit.parent_ids().collect::<Vec<_>>();
        if parent_ids.iter().any(|parent| emitted.contains(parent)) {
            return Ok((Vec::new(), snapshot.graph_refs()));
        }
        nodes.push(commit_node_from(&commit)?);
        emitted.insert(oid);
        for parent in parent_ids {
            enqueue_preview_commit(&repository, parent, &mut queued, &mut frontier, &mut pending)?;
        }
    }
    Ok((nodes, snapshot.graph_refs()))
}

fn enqueue_preview_commit<'repo>(
    repository: &'repo Repository,
    oid: Oid,
    queued: &mut HashSet<Oid>,
    frontier: &mut BinaryHeap<(i64, Oid)>,
    pending: &mut HashMap<Oid, git2::Commit<'repo>>,
) -> Result<(), Error> {
    if !queued.insert(oid) {
        return Ok(());
    }
    let (bytes, kind) = repository
        .odb()
        .and_then(|odb| odb.read_header(oid))
        .map_err(|error| git_err(PREVIEW_OPERATION, error))?;
    if kind != ObjectType::Commit || bytes > MAX_BATCH_BYTES {
        return Err(invalid(OVERSIZED_COMMIT));
    }
    let commit = repository.find_commit(oid).map_err(|error| git_err(PREVIEW_OPERATION, error))?;
    frontier.push((commit.time().seconds(), oid));
    pending.insert(oid, commit);
    Ok(())
}

#[cfg(unix)]
fn first_window<C>(
    repository: &Repository,
    tips: &[Oid],
    shallow: bool,
    checkpoint: &mut C,
) -> Result<Vec<CommitNode>, Error>
where
    C: FnMut() -> Result<(), Error>,
{
    let started = std::time::Instant::now();
    if !crate::history_topology::eligible(repository, shallow)?
        || repository
            .references_glob(REPLACE_REFS_GLOB)
            .map_err(|error| git_err(OPERATION, error))?
            .next()
            .is_some()
    {
        return Ok(Vec::new());
    }
    let Some(program) = crate::history_topology::executable()? else { return Ok(Vec::new()) };
    let setup_ms = started.elapsed().as_secs_f64() * MILLIS_PER_SECOND;
    let (order, topology) = crate::history_topology::read_prefix(
        repository,
        tips,
        FIRST_WINDOW_ROWS,
        checkpoint,
        &program,
    )?;
    let topology_ms = started.elapsed().as_secs_f64() * MILLIS_PER_SECOND;
    let mut seen = HashSet::with_capacity(order.len());
    let mut nodes = Vec::with_capacity(order.len());
    let odb = repository.odb().map_err(|error| git_err(OPERATION, error))?;
    for oid in order {
        checkpoint()?;
        let (bytes, kind) = odb.read_header(oid).map_err(|error| git_err(OPERATION, error))?;
        if kind != ObjectType::Commit || bytes > MAX_BATCH_BYTES {
            return Err(invalid(OVERSIZED_COMMIT));
        }
        let node = commit_node(repository, oid)?;
        let entry = topology.get(&oid).ok_or_else(|| invalid(INVALID_ORDER))?;
        let parents = entry.parents.iter().map(Oid::to_string).collect::<Vec<_>>();
        if node.parents != parents || entry.parents.iter().any(|parent| seen.contains(parent)) {
            return Err(invalid(INVALID_ORDER));
        }
        seen.insert(oid);
        nodes.push(node);
    }
    tracing::event!(
        target: STARTUP_TARGET,
        tracing::Level::INFO,
        event = PREFIX_BUILT_EVENT,
        rows = nodes.len() as u64,
        topology_ms,
        setup_ms,
        total_ms = started.elapsed().as_secs_f64() * MILLIS_PER_SECOND,
    );
    Ok(nodes)
}
#[cfg(not(unix))]
fn first_window<C>(
    _repository: &Repository,
    _tips: &[Oid],
    _shallow: bool,
    _checkpoint: &mut C,
) -> Result<Vec<CommitNode>, Error>
where
    C: FnMut() -> Result<(), Error>,
{
    Ok(Vec::new())
}

#[cfg(unix)]
fn accelerated_metadata<C>(
    repository: &Repository,
    tips: &[Oid],
    shallow: bool,
    checkpoint: &mut C,
) -> Result<Option<HashMap<Oid, Metadata>>, Error>
where
    C: FnMut() -> Result<(), Error>,
{
    if !crate::history_topology::eligible(repository, shallow)? {
        return Ok(None);
    }
    let Some(program) = crate::history_topology::executable()? else { return Ok(None) };
    let topology = crate::history_topology::read(repository, tips, checkpoint, &program)?;
    let mut metadata = HashMap::with_capacity(topology.len());
    for (id, entry) in &topology {
        checkpoint()?;
        metadata.insert(
            *id,
            Metadata {
                timestamp: Some(entry.timestamp),
                children: 0,
                expected_parents: Some(crate::history_topology::parent_fingerprint(
                    &entry.parents,
                )?),
            },
        );
    }
    for entry in topology.values() {
        checkpoint()?;
        for parent in &entry.parents {
            let parent = metadata.get_mut(parent).ok_or_else(|| invalid(INVALID_ORDER))?;
            parent.children =
                parent.children.checked_add(1).ok_or_else(|| invalid(INVALID_ORDER))?;
        }
    }
    Ok(Some(metadata))
}
#[cfg(not(unix))]
fn accelerated_metadata<C>(
    _repository: &Repository,
    _tips: &[Oid],
    _shallow: bool,
    _checkpoint: &mut C,
) -> Result<Option<HashMap<Oid, Metadata>>, Error>
where
    C: FnMut() -> Result<(), Error>,
{
    Ok(None)
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_string() }
}

fn parents_from_bytes(repository: &Repository, data: &[u8]) -> Result<Vec<Oid>, Error> {
    let mut parents = Vec::new();
    for line in data.split(|byte| *byte == b'\n') {
        if line.is_empty() {
            break;
        }
        if let Some(parent) = line.strip_prefix(b"parent ") {
            let parent =
                std::str::from_utf8(parent).map_err(|error| invalid(&error.to_string()))?;
            parents.push(
                crate::validation::parse_repository_oid(repository, parent)
                    .map_err(|error| git_err(OPERATION, error))?,
            );
        }
    }
    Ok(parents)
}

fn immutable_timestamp(data: &[u8]) -> Result<i64, Error> {
    let committer = data
        .split(|byte| *byte == b'\n')
        .take_while(|line| !line.is_empty())
        .find_map(|line| line.strip_prefix(b"committer "))
        .ok_or_else(|| invalid(INVALID_COMMITTER))?;
    let email_end = committer
        .iter()
        .rposition(|byte| *byte == b'>')
        .ok_or_else(|| invalid(INVALID_COMMITTER))?;
    let Some(time) = committer.get(email_end + 2..) else {
        return Ok(UNDATED_TIMESTAMP);
    };
    if time.is_empty() {
        return Ok(UNDATED_TIMESTAMP);
    }
    let whitespace =
        time.iter().take_while(|byte| byte.is_ascii_whitespace() || **byte == b'\x0b').count();
    let time = &time[whitespace..];
    let digits_start = usize::from(matches!(time.first(), Some(b'+' | b'-')));
    let digits = time[digits_start..].iter().take_while(|byte| byte.is_ascii_digit()).count();
    if digits == 0 {
        return Err(invalid(INVALID_COMMITTER));
    }
    std::str::from_utf8(&time[..digits_start + digits])
        .map_err(|error| invalid(&error.to_string()))?
        .parse()
        .map_err(|_| invalid(INVALID_COMMITTER))
}
