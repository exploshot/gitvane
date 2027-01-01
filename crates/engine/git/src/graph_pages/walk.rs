use super::*;

const ROOT_CURSOR_BUDGET_CHECK_INTERVAL: usize = CHECKPOINT_INTERVAL / 4;
const MAX_DATED_SEEN_COMMITS: usize = 256;
const MAX_ROOT_ASSOCIATIONS: usize = MAX_FRONTIER_COMMITS * 2;
const UNKNOWN_WALK_RECORD: &str = "log walk left the resumable frontier";
const MISSING_WALK_STATE: &str = "log cursor carries no walk state";

#[derive(Default)]
struct WalkQueue {
    order: BTreeMap<u64, Oid>,
    slots: HashMap<Oid, u64>,
    next: u64,
}

impl WalkQueue {
    fn push(&mut self, oid: Oid) {
        if let hash_map::Entry::Vacant(slot) = self.slots.entry(oid) {
            slot.insert(self.next);
            self.order.insert(self.next, oid);
            self.next += 1;
        }
    }

    fn remove(&mut self, oid: &Oid) -> bool {
        self.slots.remove(oid).is_some_and(|slot| self.order.remove(&slot).is_some())
    }

    fn oids(&self) -> Vec<String> {
        self.order.values().map(Oid::to_string).collect()
    }
}

impl ResumeWalk {
    pub(super) fn is_well_formed(&self) -> bool {
        match self {
            Self::Dated(dated) => {
                well_formed_commits(&dated.queue)
                    && dated.seen.len() <= MAX_DATED_SEEN_COMMITS
                    && dated.seen.iter().all(|(oid, _)| crate::validation::is_canonical_oid(oid))
                    && dated.roots.len() <= MAX_ROOT_ASSOCIATIONS
                    && dated.roots.iter().map(|(_, roots)| roots.len()).sum::<usize>()
                        <= MAX_ROOT_ASSOCIATIONS
                    && dated.roots.iter().all(|(oid, roots)| {
                        crate::validation::is_canonical_oid(oid)
                            && roots.iter().all(|root| crate::validation::is_canonical_oid(root))
                    })
            }
            Self::Topo(topo) => well_formed_commits(&topo.stack),
            Self::Replay => true,
        }
    }
}

fn well_formed_commits(commits: &[String]) -> bool {
    !commits.is_empty()
        && commits.len() <= MAX_FRONTIER_COMMITS
        && commits.iter().all(|oid| crate::validation::is_canonical_oid(oid))
}

impl PagePlan {
    pub(super) fn for_position(
        walk: &LogWalk<'_>,
        position: &StreamedLogPosition,
    ) -> Result<Self, Error> {
        let limited = !walk.hidden.is_empty() || walk.filter.since.is_some();
        if walk.filter.until.is_some() || (walk.graph && limited) {
            return Ok(Self::Replay);
        }
        match (position.index, &position.walk, walk.graph) {
            (0, _, false) => {
                let mut unique = HashSet::new();
                let queue = walk
                    .starts
                    .iter()
                    .filter(|start| unique.insert(start.as_str()))
                    .cloned()
                    .collect();
                Ok(Self::Dated(DatedWalk { queue, seen: Vec::new(), roots: Vec::new() }))
            }
            (0, _, true) => Ok(Self::Topo(None)),
            (_, Some(ResumeWalk::Dated(dated)), false) => Ok(Self::Dated(dated.clone())),
            (_, Some(ResumeWalk::Topo(topo)), true) => Ok(Self::Topo(Some(topo.clone()))),
            (_, Some(ResumeWalk::Replay), _) => Ok(Self::Replay),
            _ => Err(unresumable(walk.snapshot_id, MISSING_WALK_STATE)),
        }
    }
}

fn since_filter(filter: &LogFilter) -> LogFilter {
    LogFilter { since: filter.since.clone(), paths: filter.paths.clone(), ..LogFilter::default() }
}

pub(super) fn dated_seen(state: &DatedWalk) -> Result<HashMap<Oid, i64>, Error> {
    state
        .seen
        .iter()
        .map(|(oid, time)| Ok((crate::validation::validated_oid(oid)?, *time)))
        .collect()
}

struct DatedScan<'a> {
    snapshot_id: &'a str,
    seen: HashMap<Oid, i64>,
    roots: HashMap<Oid, HashSet<Oid>>,
    queue: WalkQueue,
    known: HashSet<Oid>,
    last: Oid,
    has_more: bool,
    popped: Vec<LogRecord>,
    boundary: Option<Vec<String>>,
}

impl<'a> DatedScan<'a> {
    fn new(
        snapshot_id: &'a str,
        state: &DatedWalk,
        last: Oid,
        has_more: bool,
    ) -> Result<Self, Error> {
        let seen = dated_seen(state)?;
        let roots = state
            .roots
            .iter()
            .map(|(oid, roots)| {
                let oid = crate::validation::validated_oid(oid)?;
                let roots = if roots.is_empty() {
                    HashSet::from([oid])
                } else {
                    roots
                        .iter()
                        .map(|root| crate::validation::validated_oid(root))
                        .collect::<Result<HashSet<_>, _>>()?
                };
                Ok((oid, roots))
            })
            .collect::<Result<HashMap<_, _>, Error>>()?;
        let mut queue = WalkQueue::default();
        let mut known = seen.keys().copied().collect::<HashSet<_>>();
        for start in &state.queue {
            let oid = crate::validation::validated_oid(start)?;
            queue.push(oid);
            known.insert(oid);
        }
        Ok(Self {
            snapshot_id,
            seen,
            roots,
            queue,
            known,
            last,
            has_more,
            popped: Vec::new(),
            boundary: None,
        })
    }

    fn reaches_last(&mut self, (oid, time, parents): LogRecord) -> Result<bool, Error> {
        if self.seen.contains_key(&oid) {
            self.queue.remove(&oid);
            for parent in &parents {
                if self.known.insert(*parent) {
                    self.queue.push(*parent);
                }
            }
            return Ok(false);
        }
        if !self.queue.remove(&oid) {
            return Err(unresumable(self.snapshot_id, UNKNOWN_WALK_RECORD));
        }
        for parent in &parents {
            if self.known.insert(*parent) {
                self.queue.push(*parent);
            }
        }
        self.popped.push((oid, time, parents));
        if oid != self.last {
            return Ok(false);
        }
        self.boundary = Some(self.queue.oids());
        Ok(true)
    }

    fn resume<F>(self, repo: &Repository, checkpoint: &mut F) -> Result<Option<ResumeWalk>, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        let queue = self.boundary.ok_or_else(|| unresumable(self.snapshot_id, WALK_INCOMPLETE))?;
        if !self.has_more {
            return Ok(None);
        }
        if queue.len() > MAX_FRONTIER_COMMITS {
            return Ok(Some(ResumeWalk::Replay));
        }
        let frontier = queue
            .iter()
            .map(|oid| crate::validation::validated_oid(oid))
            .collect::<Result<Vec<_>, _>>()?;
        let frontier_members = frontier.iter().copied().collect::<HashSet<_>>();
        let Some(ancestry) = popped_frontier_ancestry(&self.popped, &frontier_members) else {
            return Ok(Some(ResumeWalk::Replay));
        };
        let candidates = self
            .seen
            .into_iter()
            .chain(self.popped.iter().map(|(oid, time, _)| (*oid, *time)))
            .filter(|(oid, _)| {
                ancestry.get(oid).is_none_or(|members| members.len() < frontier_members.len())
            })
            .collect::<Vec<_>>();
        let mut roots = self.roots;
        let mut root_cache = roots
            .iter()
            .map(|(oid, values)| (*oid, Arc::new(values.clone())))
            .collect::<HashMap<_, _>>();
        let mut root_steps = 0;
        let mut frontier_merge_parents = HashSet::new();
        let mut merge_parents = HashMap::new();
        let popped_parents = self
            .popped
            .iter()
            .flat_map(|(_, _, parents)| parents.iter().copied())
            .collect::<HashSet<_>>();
        if repo.is_shallow() {
            roots.clear();
        } else if !candidates.is_empty() || !roots.is_empty() {
            for (oid, _, parents) in &self.popped {
                if parents.len() == 1 {
                    if let Some(values) = roots.get(oid).cloned() {
                        roots.entry(parents[0]).or_insert_with(|| values.clone());
                        root_cache.entry(parents[0]).or_insert_with(|| Arc::new(values));
                    }
                } else if parents.len() > 1 {
                    for parent in parents {
                        if let hash_map::Entry::Vacant(entry) = roots.entry(*parent) {
                            let Some(found) = commit_roots(
                                repo,
                                *parent,
                                &mut root_cache,
                                &mut merge_parents,
                                &mut root_steps,
                                checkpoint,
                            )?
                            else {
                                return Ok(Some(ResumeWalk::Replay));
                            };
                            entry.insert(found);
                            if roots.len().is_multiple_of(ROOT_CURSOR_BUDGET_CHECK_INTERVAL)
                                && !rooted_cursor_fits(&queue, &roots)?
                            {
                                return Ok(Some(ResumeWalk::Replay));
                            }
                        }
                    }
                }
            }
            for oid in frontier.iter().copied().chain(candidates.iter().map(|(oid, _)| *oid)) {
                if let hash_map::Entry::Vacant(entry) = roots.entry(oid) {
                    let Some(found) = commit_roots(
                        repo,
                        oid,
                        &mut root_cache,
                        &mut merge_parents,
                        &mut root_steps,
                        checkpoint,
                    )?
                    else {
                        return Ok(Some(ResumeWalk::Replay));
                    };
                    entry.insert(found);
                    if roots.len().is_multiple_of(ROOT_CURSOR_BUDGET_CHECK_INTERVAL)
                        && !rooted_cursor_fits(&queue, &roots)?
                    {
                        return Ok(Some(ResumeWalk::Replay));
                    }
                }
            }
            for oid in &frontier {
                let parents = if let Some(parents) = merge_parents.remove(oid) {
                    parents
                } else if popped_parents.contains(oid) {
                    let commit =
                        repo.find_commit(*oid).map_err(|error| git_err(PAGE_OPERATION, error))?;
                    commit.parent_ids().collect::<Vec<_>>()
                } else {
                    Vec::new()
                };
                if parents.len() > 1 {
                    for parent in parents {
                        frontier_merge_parents.insert(parent);
                        if let hash_map::Entry::Vacant(entry) = roots.entry(parent) {
                            let Some(found) = commit_roots(
                                repo,
                                parent,
                                &mut root_cache,
                                &mut merge_parents,
                                &mut root_steps,
                                checkpoint,
                            )?
                            else {
                                return Ok(Some(ResumeWalk::Replay));
                            };
                            entry.insert(found);
                            if roots.len().is_multiple_of(ROOT_CURSOR_BUDGET_CHECK_INTERVAL)
                                && !rooted_cursor_fits(&queue, &roots)?
                            {
                                return Ok(Some(ResumeWalk::Replay));
                            }
                        }
                    }
                }
            }
        }
        let mut frontier_root_members: HashMap<Oid, usize> = HashMap::new();
        for root in frontier.iter().filter_map(|oid| roots.get(oid)).flatten() {
            *frontier_root_members.entry(*root).or_default() += 1;
        }
        let unknown_frontier_roots =
            frontier.iter().any(|oid| roots.get(oid).is_none_or(HashSet::is_empty));
        let wanted = candidates
            .iter()
            .filter(|(oid, _)| {
                unknown_frontier_roots
                    || roots.get(oid).is_none_or(|candidate_roots| {
                        candidate_roots.is_empty()
                            || candidate_roots.iter().any(|root| {
                                let ancestors = ancestry
                                    .get(oid)
                                    .into_iter()
                                    .flatten()
                                    .filter(|member| {
                                        roots
                                            .get(*member)
                                            .is_some_and(|values| values.contains(root))
                                    })
                                    .count();
                                frontier_root_members
                                    .get(root)
                                    .is_some_and(|count| *count > ancestors)
                            })
                    })
            })
            .map(|(oid, _)| *oid)
            .collect::<HashSet<_>>();
        let reachable = match frontier_reachable(repo, &frontier, wanted, checkpoint)? {
            Some(reachable) => reachable,
            None => return Ok(Some(ResumeWalk::Replay)),
        };
        let seen =
            candidates.into_iter().filter(|(oid, _)| reachable.contains(oid)).collect::<Vec<_>>();
        if seen.len() > MAX_DATED_SEEN_COMMITS {
            return Ok(Some(ResumeWalk::Replay));
        }
        let mut retained = frontier
            .iter()
            .copied()
            .chain(seen.iter().map(|(oid, _)| *oid))
            .collect::<HashSet<_>>();
        retained.extend(frontier_merge_parents);
        let mut retained_roots = if roots.is_empty() {
            Vec::new()
        } else {
            retained
                .into_iter()
                .map(|oid| {
                    let values = roots
                        .remove(&oid)
                        .ok_or_else(|| invalid("dated walk lost ancestry roots"))?;
                    let mut values = if values.len() == 1 && values.contains(&oid) {
                        Vec::new()
                    } else {
                        values.into_iter().map(|root| root.to_string()).collect::<Vec<_>>()
                    };
                    values.sort();
                    Ok((oid.to_string(), values))
                })
                .collect::<Result<Vec<_>, Error>>()?
        };
        if retained_roots.len() > MAX_ROOT_ASSOCIATIONS
            || retained_roots.iter().map(|(_, values)| values.len()).sum::<usize>()
                > MAX_ROOT_ASSOCIATIONS
        {
            return Ok(Some(ResumeWalk::Replay));
        }
        retained_roots.sort_by(|left, right| left.0.cmp(&right.0));
        let dated = DatedWalk {
            queue,
            seen: seen.into_iter().map(|(oid, time)| (oid.to_string(), time)).collect(),
            roots: retained_roots,
        };
        if !rooted_cursor_fits_dated(&dated)? {
            return Ok(Some(ResumeWalk::Replay));
        }
        Ok(Some(ResumeWalk::Dated(dated)))
    }
}

fn rooted_cursor_fits(queue: &[String], roots: &HashMap<Oid, HashSet<Oid>>) -> Result<bool, Error> {
    let entries = roots
        .iter()
        .map(|(oid, values)| {
            let values = if values.len() == 1 && values.contains(oid) {
                Vec::new()
            } else {
                values.iter().map(Oid::to_string).collect()
            };
            (oid.to_string(), values)
        })
        .collect::<Vec<_>>();
    rooted_cursor_fits_dated(&DatedWalk { queue: queue.to_vec(), seen: Vec::new(), roots: entries })
}

fn rooted_cursor_fits_dated(dated: &DatedWalk) -> Result<bool, Error> {
    let position = StreamedLogPosition {
        index: MAX_NODES,
        seed_filter: None,
        positive_refs: Vec::new(),
        lanes: Vec::new(),
        text_graph: TextGraphState::default(),
        medium_text_graph: TextGraphState::default(),
        next_graph_commit: None,
        walk: Some(ResumeWalk::Dated(dated.clone())),
    };
    Ok(encoded_size(&position)? <= MAX_WALK_STATE_BYTES)
}

fn popped_frontier_ancestry(
    popped: &[LogRecord],
    frontier: &HashSet<Oid>,
) -> Option<HashMap<Oid, HashSet<Oid>>> {
    let popped_parents = popped
        .iter()
        .map(|(oid, _, parents)| (*oid, parents.as_slice()))
        .collect::<HashMap<_, _>>();
    let mut ancestry: HashMap<Oid, HashSet<Oid>> = HashMap::new();
    let mut entries = 0;
    for (start, _, parents) in popped {
        let mut pending = vec![(*start, parents.as_slice(), false)];
        while let Some((oid, parents, expanded)) = pending.pop() {
            if ancestry.contains_key(&oid) {
                continue;
            }
            if expanded {
                let mut members = HashSet::new();
                for parent in parents {
                    if frontier.contains(parent) {
                        members.insert(*parent);
                    }
                    members.extend(ancestry.get(parent).into_iter().flatten().copied());
                }
                entries += members.len();
                if entries > MAX_NODES {
                    return None;
                }
                ancestry.insert(oid, members);
                continue;
            }
            pending.push((oid, parents, true));
            pending.extend(
                parents.iter().filter(|parent| !ancestry.contains_key(*parent)).filter_map(
                    |parent| {
                        popped_parents
                            .get(parent)
                            .map(|grandparents| (*parent, *grandparents, false))
                    },
                ),
            );
        }
    }
    Some(ancestry)
}

fn commit_roots<F>(
    repo: &Repository,
    tip: Oid,
    cache: &mut HashMap<Oid, Arc<HashSet<Oid>>>,
    merge_parents: &mut HashMap<Oid, Vec<Oid>>,
    steps: &mut usize,
    checkpoint: &mut F,
) -> Result<Option<HashSet<Oid>>, Error>
where
    F: FnMut() -> Result<(), Error>,
{
    let mut pending: Vec<(Oid, Option<Vec<Oid>>)> = vec![(tip, None)];
    while let Some((oid, parents)) = pending.pop() {
        if cache.contains_key(&oid) {
            continue;
        }
        if let Some(parents) = parents {
            let roots = match parents.as_slice() {
                [] => Arc::new(HashSet::from([oid])),
                [parent] => Arc::clone(
                    cache.get(parent).ok_or_else(|| invalid("commit root walk lost a parent"))?,
                ),
                _ => {
                    let mut roots = HashSet::new();
                    for parent in parents {
                        let parent_roots = cache
                            .get(&parent)
                            .ok_or_else(|| invalid("commit root walk lost a parent"))?;
                        roots.extend(parent_roots.iter().copied());
                    }
                    Arc::new(roots)
                }
            };
            cache.insert(oid, roots);
            continue;
        }
        checkpoint()?;
        if *steps >= MAX_NODES {
            return Ok(None);
        }
        *steps += 1;
        let commit = repo.find_commit(oid).map_err(|error| git_err(PAGE_OPERATION, error))?;
        let parents = commit.parent_ids().collect::<Vec<_>>();
        if parents.len() > 1 {
            merge_parents.insert(oid, parents.clone());
        }
        pending.push((oid, Some(parents.clone())));
        pending.extend(parents.into_iter().rev().map(|parent| (parent, None)));
    }
    let roots = cache.get(&tip).ok_or_else(|| invalid("commit root walk lost its tip"))?;
    Ok(Some(roots.as_ref().clone()))
}

fn frontier_reachable<F>(
    repo: &Repository,
    frontier: &[Oid],
    mut wanted: HashSet<Oid>,
    checkpoint: &mut F,
) -> Result<Option<HashSet<Oid>>, Error>
where
    F: FnMut() -> Result<(), Error>,
{
    let mut reachable = HashSet::new();
    if wanted.is_empty() {
        return Ok(Some(reachable));
    }
    let mut revwalk = repo.revwalk().map_err(|error| git_err(PAGE_OPERATION, error))?;
    for tip in frontier {
        revwalk.push(*tip).map_err(|error| git_err(PAGE_OPERATION, error))?;
    }
    for (index, oid) in revwalk.enumerate() {
        if index.is_multiple_of(CHECKPOINT_INTERVAL) {
            checkpoint()?;
        }
        if index >= MAX_NODES {
            return Ok(None);
        }
        let oid = oid.map_err(|error| git_err(PAGE_OPERATION, error))?;
        if wanted.remove(&oid) {
            reachable.insert(oid);
            if wanted.is_empty() {
                break;
            }
        }
    }
    Ok(Some(reachable))
}

pub(super) fn advance_dated<F>(
    walk: &LogWalk<'_>,
    state: &DatedWalk,
    last: Oid,
    has_more: bool,
    checkpoint: &mut F,
) -> Result<Option<ResumeWalk>, Error>
where
    F: FnMut() -> Result<(), Error>,
{
    let mut scan = DatedScan::new(walk.snapshot_id, state, last, has_more)?;
    let filter = since_filter(walk.filter);
    let mut walker = LogWalker::new(
        walk.repo,
        &LogRange {
            positive: &state.queue,
            hidden: walk.hidden,
            filter: &filter,
            order: LogOrder::Dated,
            skip: 0,
            count: None,
        },
        checkpoint,
    )?;
    while let Some(record) = walker.next_record(checkpoint)? {
        if scan.reaches_last(record)? {
            break;
        }
    }
    scan.resume(walk.repo, checkpoint)
}

pub(super) fn advance_dated_records(
    walk: &LogWalk<'_>,
    state: &DatedWalk,
    records: &[LogRecord],
    last: Oid,
    has_more: bool,
    checkpoint: &mut impl FnMut() -> Result<(), Error>,
) -> Result<Option<ResumeWalk>, Error> {
    let mut scan = DatedScan::new(walk.snapshot_id, state, last, has_more)?;
    for record in records {
        if scan.reaches_last(record.clone())? {
            break;
        }
    }
    scan.resume(walk.repo, checkpoint)
}
