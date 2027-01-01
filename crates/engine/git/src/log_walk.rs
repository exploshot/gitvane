use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex, OnceLock};

use git2::{Commit, ErrorCode, Mailmap, ObjectType, Oid, Repository};
use regex::bytes::Regex;
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::repository_insights::ActivityCommit;

use crate::git_environment::{optional_config, readable_repo_config};
use crate::graph_pages::{LogFilter, validate_log_filter};
use crate::history_topology::{CommitGraphFile, ReplaceMap, Topology, UNRANKED, has_replace_refs};
use crate::repository::git_err;

pub(crate) const LOG_OPERATION: &str = "filter_log";
const DEFAULT_LOG_REVISION: &str = "HEAD";
const MAILMAP_KEY: &str = "log.mailmap";
const PATTERN_TYPE_KEY: &str = "grep.patternType";
const EXTENDED_PATTERN_KEY: &str = "grep.extendedRegexp";
const UNKNOWN_PATTERN_TYPE: &str = "grep.patternType is not supported";
const UNKNOWN_DATE: &str = "log filter date is not understood";
const LOST_COMMIT: &str = "log walk lost a commit";
const EXCLUDED_LOOKAHEAD: usize = 5;
const ESCAPE: char = '\\';
const WORD_START: &str = r"\b{start}";
const WORD_END: &str = r"\b{end}";
const CLASS_END: &str = ":]";

type PathEntries = Rc<Vec<Option<(Oid, i32)>>>;

pub(crate) type LogRecord = (Oid, i64, Vec<Oid>);

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LogOrder {
    Dated,
    Topological,
    DatedTopological,
    Resumed,
    Unwalked,
}

impl LogOrder {
    pub(crate) fn for_graph(graph: bool) -> Self {
        if graph { Self::Topological } else { Self::Dated }
    }

    fn is_topological(self) -> bool {
        matches!(self, Self::Topological | Self::DatedTopological | Self::Resumed)
    }
}

pub(crate) struct LogRange<'a> {
    pub(crate) positive: &'a [String],
    pub(crate) hidden: &'a [String],
    pub(crate) filter: &'a LogFilter,
    pub(crate) order: LogOrder,
    pub(crate) skip: usize,
    pub(crate) count: Option<usize>,
}

pub(crate) struct DrawnCommit {
    pub(crate) oid: Oid,
    pub(crate) parents: Vec<Oid>,
    pub(crate) drawn_parents: Vec<String>,
}

pub(crate) fn walk_log<F>(
    repo: &Repository,
    range: &LogRange<'_>,
    checkpoint: &mut F,
) -> Result<Vec<LogRecord>, Error>
where
    F: FnMut() -> Result<(), Error>,
{
    let mut walker = LogWalker::new(repo, range, checkpoint)?;
    let mut records = Vec::new();
    while let Some(record) = walker.next_record(checkpoint)? {
        records.push(record);
    }
    Ok(records)
}

pub(crate) fn drawn_commits<F>(
    repo: &Repository,
    range: &LogRange<'_>,
    checkpoint: &mut F,
) -> Result<Vec<DrawnCommit>, Error>
where
    F: FnMut() -> Result<(), Error>,
{
    let mut walker = LogWalker::new(repo, range, checkpoint)?;
    let mut drawn = Vec::new();
    while let Some((oid, _, _)) = walker.next_record(checkpoint)? {
        let parents = walker.changed_parents(oid, checkpoint)?;
        let mut drawn_parents = Vec::new();
        for parent in &parents {
            if walker.selects(*parent)? {
                drawn_parents.push(parent.to_string());
            }
        }
        drawn.push(DrawnCommit { oid, parents, drawn_parents });
    }
    Ok(drawn)
}

struct WalkedCommit {
    time: i64,
    generation: u32,
    parents: Vec<Oid>,
    waiting: usize,
    queued: bool,
    settled: bool,
    emitted: bool,
    unchanged: bool,
}

pub(crate) struct LogWalker<'a> {
    repo: &'a Repository,
    graph: Option<Arc<CommitGraphFile>>,
    replace: ReplaceMap,
    cached_history: Option<Arc<Vec<Oid>>>,
    cached_cursor: usize,
    first_parent: bool,
    order: LogOrder,
    skip: usize,
    count: Option<usize>,
    paths: &'a [String],
    since: Option<i64>,
    until: Option<i64>,
    author: Option<AuthorPattern>,
    commits: HashMap<Oid, WalkedCommit>,
    excluded: HashSet<Oid>,
    bottom: HashSet<Oid>,
    queue: BinaryHeap<(u32, i64, Reverse<usize>, Oid)>,
    included_in_queue: usize,
    entries: HashMap<Oid, PathEntries>,
    listed: Option<std::vec::IntoIter<Oid>>,
    starts: Vec<Oid>,
    ready: BinaryHeap<(i64, usize, Oid)>,
    pushed: usize,
    expanded: usize,
    emitted: Vec<(Oid, bool)>,
}

impl<'a> LogWalker<'a> {
    pub(crate) fn new<F>(
        repo: &'a Repository,
        range: &LogRange<'a>,
        checkpoint: &mut F,
    ) -> Result<Self, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        Self::new_first_parent(repo, range, false, checkpoint)
    }

    pub(crate) fn new_first_parent<F>(
        repo: &'a Repository,
        range: &LogRange<'a>,
        first_parent: bool,
        checkpoint: &mut F,
    ) -> Result<Self, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        validate_log_filter(range.filter)?;
        let bottom = resolve_commits(repo, range.hidden)?;
        let positive = if range.positive.is_empty() && range.hidden.is_empty() {
            resolve_commits(repo, &[DEFAULT_LOG_REVISION.to_owned()])?
        } else {
            resolve_commits(repo, range.positive)?
        };
        let author = range.filter.author.as_deref();
        let reads_graph = range.order.is_topological() || !bottom.is_empty();
        let replace = ReplaceMap::load(repo)?;
        let mut walker = Self {
            repo,
            graph: if reads_graph { CommitGraphFile::open(repo)? } else { None },
            replace,
            cached_history: None,
            cached_cursor: 0,
            first_parent,
            order: range.order,
            skip: range.skip,
            count: range.count,
            paths: &range.filter.paths,
            since: range.filter.since.as_deref().map(date_seconds).transpose()?,
            until: range.filter.until.as_deref().map(date_seconds).transpose()?,
            author: author.map(|pattern| AuthorPattern::new(repo, pattern)).transpose()?,
            commits: HashMap::new(),
            excluded: bottom.iter().copied().collect(),
            bottom: bottom.iter().copied().collect(),
            queue: BinaryHeap::new(),
            included_in_queue: 0,
            entries: HashMap::new(),
            listed: None,
            starts: Vec::new(),
            ready: BinaryHeap::new(),
            pushed: 0,
            expanded: 0,
            emitted: Vec::new(),
        };
        if first_parent && !bottom.is_empty() {
            // Exclusion floods full ancestry, not just the first-parent line.
            let mut hidden = repo.revwalk().map_err(|error| git_err(LOG_OPERATION, error))?;
            for oid in &bottom {
                hidden.push(*oid).map_err(|error| git_err(LOG_OPERATION, error))?;
            }
            for oid in hidden {
                checkpoint()?;
                walker.excluded.insert(oid.map_err(|error| git_err(LOG_OPERATION, error))?);
            }
        }
        if !first_parent
            && walker.graph.is_none()
            && walker.is_lazy()
            && range.order == LogOrder::Topological
            && walker.paths.is_empty()
            && range.skip > 0
            && range.count.is_some()
            && !positive.is_empty()
            && !has_replace_refs(repo)?
        {
            walker.cached_history = cached_full_topo_order(repo, &positive, checkpoint)?;
        }
        if walker.cached_history.is_some() {
            if walker.author.is_none() {
                walker.cached_cursor = std::mem::take(&mut walker.skip);
            }
            return Ok(walker);
        }
        for oid in positive.iter().chain(&bottom) {
            walker.enqueue(*oid)?;
        }
        for oid in bottom {
            let parents = walker.commit(oid)?.parents.clone();
            for parent in parents {
                walker.exclude(parent);
            }
        }
        if walker.is_lazy() {
            walker.start(positive)?;
        }
        Ok(walker)
    }

    pub(crate) fn reads_commit_graph(&self) -> bool {
        self.graph.is_some()
    }

    pub(crate) fn next_record<F>(&mut self, checkpoint: &mut F) -> Result<Option<LogRecord>, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        while self.count != Some(0) {
            let Some(oid) = self.advance(checkpoint)? else { break };
            if !self.selects(oid)? {
                continue;
            }
            if self.skip > 0 {
                self.skip -= 1;
                continue;
            }
            self.count = self.count.map(|left| left - 1);
            let commit = self.commit(oid)?;
            return Ok(Some((oid, commit.time, commit.parents.clone())));
        }
        Ok(None)
    }

    pub(crate) fn frontier(&self, last: Oid) -> Result<Option<Vec<String>>, Error> {
        let mut children = HashMap::<Oid, usize>::new();
        for commit in self.commits.values().filter(|commit| !commit.queued) {
            for parent in &commit.parents {
                *children.entry(*parent).or_default() += 1;
            }
        }
        let mut stack = self.starts.clone();
        let mut passed = HashSet::new();
        let mut emitted = self.emitted.iter();
        for (oid, _) in emitted.by_ref() {
            passed.insert(*oid);
            for parent in &self.commit(*oid)?.parents {
                if let Some(count) = children.get_mut(parent) {
                    *count -= 1;
                    if *count == 0 {
                        stack.push(*parent);
                    }
                }
            }
            if *oid == last {
                break;
            }
        }
        passed.extend(children.into_iter().filter(|(_, count)| *count > 0).map(|(oid, _)| oid));
        let mut frontier = stack
            .into_iter()
            .rev()
            .filter(|oid| passed.insert(*oid))
            .map(|oid| oid.to_string())
            .collect::<Vec<_>>();
        frontier.reverse();
        let resumes = self.graph.is_some()
            || (frontier.len() == 1 && emitted.next().is_some_and(|(_, alone)| *alone));
        Ok(resumes.then_some(frontier))
    }

    fn is_lazy(&self) -> bool {
        self.order.is_topological()
            && self.bottom.is_empty()
            && self.since.is_none()
            && self.until.is_none()
    }

    fn start(&mut self, positive: Vec<Oid>) -> Result<(), Error> {
        self.starts = positive;
        if self.order != LogOrder::Resumed {
            let mut dated = self
                .starts
                .iter()
                .rev()
                .map(|oid| Ok((self.commit(*oid)?.time, *oid)))
                .collect::<Result<Vec<_>, Error>>()?;
            dated.sort_by_key(|(time, _)| *time);
            self.starts = dated.into_iter().map(|(_, oid)| oid).collect();
        }
        for oid in self.starts.clone() {
            self.push_ready(oid)?;
        }
        Ok(())
    }

    fn advance<F>(&mut self, checkpoint: &mut F) -> Result<Option<Oid>, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        if let Some(order) = self.cached_history.clone() {
            return self.advance_cached(&order, checkpoint);
        }
        if self.is_lazy() {
            return self.next_ready(checkpoint);
        }
        if self.order.is_topological() || !self.bottom.is_empty() {
            let mut listed = match self.listed.take() {
                Some(listed) => listed,
                None => self.limited(checkpoint)?.into_iter(),
            };
            let oid = listed.next();
            self.listed = Some(listed);
            return Ok(oid);
        }
        while let Some((oid, time)) = self.pop()? {
            checkpoint()?;
            if self.is_expired(time) {
                continue;
            }
            self.simplify(oid)?;
            if self.order == LogOrder::Dated {
                self.enqueue_parents(oid)?;
            }
            return Ok(Some(oid));
        }
        Ok(None)
    }

    fn advance_cached<F>(&mut self, order: &[Oid], checkpoint: &mut F) -> Result<Option<Oid>, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        let Some(&oid) = order.get(self.cached_cursor) else { return Ok(None) };
        self.cached_cursor += 1;
        checkpoint()?;
        self.load_cached_commit(oid)?;
        let parents = self.commit(oid)?.parents.clone();
        for parent in parents {
            self.load_cached_commit(parent)?;
        }
        Ok(Some(oid))
    }

    fn load_cached_commit(&mut self, oid: Oid) -> Result<(), Error> {
        if self.commits.contains_key(&oid) {
            return Ok(());
        }
        let loaded = Topology::load(self.repo, None, &self.replace, oid)
            .map_err(|error| git_err(LOG_OPERATION, error))?;
        self.commits.insert(
            oid,
            WalkedCommit {
                time: loaded.timestamp,
                generation: UNRANKED,
                parents: if self.first_parent {
                    loaded.parents.into_iter().take(1).collect()
                } else {
                    loaded.parents
                },
                waiting: 0,
                queued: false,
                settled: true,
                emitted: true,
                unchanged: false,
            },
        );
        Ok(())
    }

    fn next_ready<F>(&mut self, checkpoint: &mut F) -> Result<Option<Oid>, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        while let Some((_, _, oid)) = self.ready.pop() {
            if self.commit(oid)?.emitted || !self.is_ready(oid, checkpoint)? {
                continue;
            }
            let commit = self.commit_mut(oid)?;
            commit.emitted = true;
            for parent in commit.parents.clone() {
                let parent_commit = self.commit_mut(parent)?;
                parent_commit.waiting -= 1;
                if parent_commit.waiting == 0 {
                    self.push_ready(parent)?;
                }
            }
            let alone = self.expanded == self.emitted.len() + 1;
            self.emitted.push((oid, alone));
            return Ok(Some(oid));
        }
        Ok(None)
    }

    fn push_ready(&mut self, oid: Oid) -> Result<(), Error> {
        let rank = if self.order == LogOrder::DatedTopological {
            (self.commit(oid)?.time, 0)
        } else {
            self.pushed += 1;
            (0, self.pushed)
        };
        self.ready.push((rank.0, rank.1, oid));
        Ok(())
    }

    fn is_ready<F>(&mut self, oid: Oid, checkpoint: &mut F) -> Result<bool, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        loop {
            let commit = self.commit(oid)?;
            if commit.waiting > 0 {
                return Ok(false);
            }
            if !commit.queued && (commit.settled || self.precedes_queue(commit)) {
                return Ok(true);
            }
            self.expand(checkpoint)?;
        }
    }

    fn precedes_queue(&self, commit: &WalkedCommit) -> bool {
        self.queue.peek().is_none_or(|(generation, _, _, _)| {
            *generation != UNRANKED
                && commit.generation != UNRANKED
                && *generation <= commit.generation
        })
    }

    fn expand<F>(&mut self, checkpoint: &mut F) -> Result<(), Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        let Some((oid, _)) = self.pop()? else { return Err(lost_commit()) };
        checkpoint()?;
        self.expanded += 1;
        self.commit_mut(oid)?.settled = self.queue.is_empty();
        self.simplify(oid)?;
        self.enqueue_parents(oid)?;
        for parent in self.commit(oid)?.parents.clone() {
            self.commit_mut(parent)?.waiting += 1;
        }
        Ok(())
    }

    fn commit(&self, oid: Oid) -> Result<&WalkedCommit, Error> {
        self.commits.get(&oid).ok_or_else(lost_commit)
    }

    fn commit_mut(&mut self, oid: Oid) -> Result<&mut WalkedCommit, Error> {
        self.commits.get_mut(&oid).ok_or_else(lost_commit)
    }

    fn is_expired(&self, time: i64) -> bool {
        self.since.is_some_and(|since| time < since)
    }

    fn enqueue(&mut self, oid: Oid) -> Result<(), Error> {
        if self.commits.contains_key(&oid) {
            return Ok(());
        }
        let included = !self.excluded.contains(&oid);
        let loaded = match Topology::load(self.repo, self.graph.as_deref(), &self.replace, oid) {
            Ok(loaded) => loaded,
            Err(error) if error.code() == ErrorCode::NotFound && !included => return Ok(()),
            Err(error) => return Err(git_err(LOG_OPERATION, error)),
        };
        let generation = if self.is_lazy() { loaded.generation } else { UNRANKED };
        let time = loaded.timestamp;
        self.queue.push((generation, time, Reverse(self.commits.len()), oid));
        self.commits.insert(
            oid,
            WalkedCommit {
                time,
                generation,
                parents: if self.first_parent {
                    loaded.parents.into_iter().take(1).collect()
                } else {
                    loaded.parents
                },
                waiting: 0,
                queued: true,
                settled: false,
                emitted: false,
                unchanged: false,
            },
        );
        self.included_in_queue += usize::from(included);
        Ok(())
    }

    fn enqueue_parents(&mut self, oid: Oid) -> Result<(), Error> {
        let parents = self.commit(oid)?.parents.clone();
        for parent in parents {
            self.enqueue(parent)?;
        }
        Ok(())
    }

    fn pop(&mut self) -> Result<Option<(Oid, i64)>, Error> {
        let Some((_, time, _, oid)) = self.queue.pop() else { return Ok(None) };
        self.commit_mut(oid)?.queued = false;
        self.included_in_queue -= usize::from(!self.excluded.contains(&oid));
        Ok(Some((oid, time)))
    }

    fn exclude(&mut self, oid: Oid) {
        let mut pending = vec![oid];
        while let Some(oid) = pending.pop() {
            if !self.excluded.insert(oid) {
                continue;
            }
            if let Some(commit) = self.commits.get(&oid) {
                self.included_in_queue -= usize::from(commit.queued);
                pending.extend(&commit.parents);
            }
        }
    }

    fn limited<F>(&mut self, checkpoint: &mut F) -> Result<Vec<Oid>, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        let mut listed = Vec::new();
        let mut oldest = i64::MAX;
        let mut lookahead = EXCLUDED_LOOKAHEAD;
        while let Some((oid, time)) = self.pop()? {
            checkpoint()?;
            if self.is_expired(time) {
                self.exclude(oid);
            }
            if self.excluded.contains(&oid) {
                let parents = self.commit(oid)?.parents.clone();
                for parent in parents {
                    self.exclude(parent);
                }
                self.enqueue_parents(oid)?;
                let settled = self.included_in_queue == 0
                    && self.queue.peek().is_some_and(|(_, newest, _, _)| oldest > *newest);
                lookahead = if settled { lookahead - 1 } else { EXCLUDED_LOOKAHEAD };
                if lookahead == 0 {
                    break;
                }
                continue;
            }
            self.simplify(oid)?;
            self.enqueue_parents(oid)?;
            if self.until.is_none_or(|until| time <= until) {
                oldest = time;
                listed.push(oid);
            }
        }
        if self.order.is_topological() { self.topological(&listed) } else { Ok(listed) }
    }

    fn topological(&self, listed: &[Oid]) -> Result<Vec<Oid>, Error> {
        let mut children = listed.iter().map(|oid| (*oid, 0_usize)).collect::<HashMap<_, _>>();
        for oid in listed {
            for parent in &self.commit(*oid)?.parents {
                if let Some(count) = children.get_mut(parent) {
                    *count += 1;
                }
            }
        }
        let mut ready = listed
            .iter()
            .rev()
            .filter(|oid| children.get(*oid) == Some(&0))
            .copied()
            .collect::<Vec<_>>();
        let mut ordered = Vec::with_capacity(listed.len());
        while let Some(oid) = ready.pop() {
            for parent in &self.commit(oid)?.parents {
                if let Some(count) = children.get_mut(parent) {
                    *count -= 1;
                    if *count == 0 {
                        ready.push(*parent);
                    }
                }
            }
            ordered.push(oid);
        }
        Ok(ordered)
    }

    fn simplify(&mut self, oid: Oid) -> Result<(), Error> {
        if self.paths.is_empty() {
            return Ok(());
        }
        let entries = self.path_entries(oid)?;
        self.entries.remove(&oid);
        let parents = self.commit(oid)?.parents.clone();
        let mut changes = false;
        let mut followed = None;
        for parent in parents {
            let relevant = !self.excluded.contains(&parent) || self.bottom.contains(&parent);
            if self.path_entries(parent)? != entries {
                changes = true;
            } else if relevant {
                followed = Some(parent);
                break;
            }
        }
        let commit = self.commit_mut(oid)?;
        commit.unchanged = if let Some(parent) = followed {
            commit.parents = vec![parent];
            true
        } else if commit.parents.is_empty() {
            entries.iter().all(Option::is_none)
        } else {
            !changes
        };
        Ok(())
    }

    fn path_entries(&mut self, oid: Oid) -> Result<PathEntries, Error> {
        if let Some(entries) = self.entries.get(&oid) {
            return Ok(Rc::clone(entries));
        }
        let tree = self
            .repo
            .find_commit(self.replace.resolve(oid))
            .and_then(|commit| commit.tree())
            .map_err(|error| git_err(LOG_OPERATION, error))?;
        let entries = self
            .paths
            .iter()
            .map(|path| {
                let entry = optional_config(tree.get_path(Path::new(path)), LOG_OPERATION)?;
                Ok(entry.map(|entry| (entry.id(), entry.filemode_raw())))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let entries = Rc::new(entries);
        self.entries.insert(oid, Rc::clone(&entries));
        Ok(entries)
    }

    fn selects(&self, oid: Oid) -> Result<bool, Error> {
        if self.excluded.contains(&oid) {
            return Ok(false);
        }
        let commit = self.commit(oid)?;
        if commit.unchanged || self.until.is_some_and(|until| commit.time > until) {
            return Ok(false);
        }
        self.author
            .as_ref()
            .map_or(Ok(true), |author| author.matches(self.repo, &self.replace, oid))
    }

    fn changed_parents<F>(&mut self, oid: Oid, checkpoint: &mut F) -> Result<Vec<Oid>, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        let mut parents = Vec::new();
        for parent in self.commit(oid)?.parents.clone() {
            if let Some(changed) = self.nearest_change(parent, checkpoint)?
                && !parents.contains(&changed)
            {
                parents.push(changed);
            }
        }
        Ok(parents)
    }

    fn nearest_change<F>(&mut self, mut oid: Oid, checkpoint: &mut F) -> Result<Option<Oid>, Error>
    where
        F: FnMut() -> Result<(), Error>,
    {
        while !self.paths.is_empty() && !self.excluded.contains(&oid) {
            while self.commit(oid)?.queued {
                self.expand(checkpoint)?;
            }
            let commit = self.commit(oid)?;
            if !commit.unchanged {
                break;
            }
            match commit.parents.as_slice() {
                [] => return Ok(None),
                [parent] => oid = *parent,
                _ => break,
            }
        }
        Ok(Some(oid))
    }
}

fn lost_commit() -> Error {
    Error::Git { operation: LOG_OPERATION, detail: LOST_COMMIT.to_owned() }
}

#[derive(Clone)]
enum HistoryCacheEntry {
    Order(Arc<Vec<Oid>>),
    TooLarge,
}

struct CachedOrder {
    common: PathBuf,
    tips: Vec<Oid>,
    shallow_grafts: [u8; 32],
    entry: HistoryCacheEntry,
}

static ORDER_CACHE: OnceLock<Mutex<VecDeque<CachedOrder>>> = OnceLock::new();
const MAX_CACHED_ORDERS: usize = 2;
const MAX_CACHED_HISTORY_COMMITS: usize = 2_000_000;
const ORDER_CACHE_UNAVAILABLE: &str = "log order cache is unavailable";
const SHALLOW_RELATIVE_PATH: &str = "shallow";
const GRAFTS_RELATIVE_PATH: &str = "info/grafts";

fn order_cache_unavailable() -> Error {
    Error::Git { operation: LOG_OPERATION, detail: ORDER_CACHE_UNAVAILABLE.to_owned() }
}

fn read_optional_file(path: &Path) -> Result<Vec<u8>, Error> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(error) => Err(Error::Git { operation: LOG_OPERATION, detail: error.to_string() }),
    }
}

fn shallow_grafts_digest(common: &Path) -> Result<[u8; 32], Error> {
    let shallow = read_optional_file(&common.join(SHALLOW_RELATIVE_PATH))?;
    let grafts = read_optional_file(&common.join(GRAFTS_RELATIVE_PATH))?;
    let mut hasher = Sha256::new();
    hasher.update((shallow.len() as u64).to_le_bytes());
    hasher.update(&shallow);
    hasher.update((grafts.len() as u64).to_le_bytes());
    hasher.update(&grafts);
    let digest = hasher.finalize();
    let mut result = [0_u8; 32];
    result.copy_from_slice(&digest);
    Ok(result)
}

fn cached_full_topo_order<C>(
    repo: &Repository,
    tips: &[Oid],
    checkpoint: &mut C,
) -> Result<Option<Arc<Vec<Oid>>>, Error>
where
    C: FnMut() -> Result<(), Error>,
{
    let key_tips = tips.to_vec();
    let common = repo.commondir().to_path_buf();
    let shallow_grafts = shallow_grafts_digest(&common)?;
    let cache = ORDER_CACHE.get_or_init(|| Mutex::new(VecDeque::new()));
    {
        let entries = cache.lock().map_err(|_| order_cache_unavailable())?;
        if let Some(entry) = entries.iter().find(|entry| {
            entry.common == common
                && entry.tips == key_tips
                && entry.shallow_grafts == shallow_grafts
        }) {
            return Ok(match &entry.entry {
                HistoryCacheEntry::Order(order) => Some(Arc::clone(order)),
                HistoryCacheEntry::TooLarge => None,
            });
        }
    }
    let positive = tips.iter().map(Oid::to_string).collect::<Vec<_>>();
    let filter = LogFilter::default();
    let records = walk_log(
        repo,
        &LogRange {
            positive: &positive,
            hidden: &[],
            filter: &filter,
            order: LogOrder::Topological,
            skip: 0,
            count: None,
        },
        checkpoint,
    )?;
    let entry = if records.len() > MAX_CACHED_HISTORY_COMMITS {
        HistoryCacheEntry::TooLarge
    } else {
        HistoryCacheEntry::Order(Arc::new(records.into_iter().map(|(oid, _, _)| oid).collect()))
    };
    let result = match &entry {
        HistoryCacheEntry::Order(order) => Some(Arc::clone(order)),
        HistoryCacheEntry::TooLarge => None,
    };
    let mut entries = cache.lock().map_err(|_| order_cache_unavailable())?;
    entries.retain(|entry| {
        !(entry.common == common
            && entry.tips == key_tips
            && entry.shallow_grafts == shallow_grafts)
    });
    if entries.len() == MAX_CACHED_ORDERS {
        entries.pop_front();
    }
    entries.push_back(CachedOrder { common, tips: key_tips, shallow_grafts, entry });
    Ok(result)
}

fn resolve_commits(repo: &Repository, references: &[String]) -> Result<Vec<Oid>, Error> {
    let mut commits = Vec::new();
    for reference in references {
        let named = crate::own_head::revision(repo, reference)?;
        let target = repo
            .revparse_single(&named)
            .and_then(|object| {
                if object.kind() == Some(ObjectType::Tag) {
                    object.peel(ObjectType::Any)
                } else {
                    Ok(object)
                }
            })
            .map_err(|error| git_err(LOG_OPERATION, error))?;
        commits.extend(target.as_commit().map(Commit::id));
    }
    Ok(commits)
}

fn date_seconds(date: &str) -> Result<i64, Error> {
    git2::Time::parse_seconds(date)
        .map_err(|_| Error::Validation { reason: UNKNOWN_DATE.to_owned() })
}

pub(crate) fn log_mailmap(repo: &Repository) -> Result<Option<Mailmap>, Error> {
    let config = readable_repo_config(repo, LOG_OPERATION)?;
    if optional_config(config.get_bool(MAILMAP_KEY), LOG_OPERATION)? == Some(false) {
        return Ok(None);
    }
    repo.mailmap().map(Some).map_err(|error| git_err(LOG_OPERATION, error))
}

pub fn apply_author_mailmap(repo_path: &str, rows: &mut [ActivityCommit]) -> Result<(), Error> {
    let repo = crate::repository::open_repository(repo_path)?;
    let Some(mailmap) = log_mailmap(&repo)? else { return Ok(()) };
    for row in rows {
        let oid = crate::validation::parse_repository_oid(&repo, &row.sha)
            .map_err(|error| git_err(LOG_OPERATION, error))?;
        let commit = repo.find_commit(oid).map_err(|error| git_err(LOG_OPERATION, error))?;
        let author = log_author(&commit, Some(&mailmap))?;
        row.author = String::from_utf8_lossy(author.name_bytes()).into_owned();
    }
    Ok(())
}

pub(crate) fn log_author(
    commit: &Commit<'_>,
    mailmap: Option<&Mailmap>,
) -> Result<git2::Signature<'static>, Error> {
    let encoding = commit.message_encoding().map_err(|error| git_err(LOG_OPERATION, error))?;
    mapped_signature(&commit.author(), encoding, mailmap)
}

pub(crate) fn mapped_signature(
    raw: &git2::Signature<'_>,
    encoding: Option<&str>,
    mailmap: Option<&Mailmap>,
) -> Result<git2::Signature<'static>, Error> {
    let Some(mailmap) = mailmap else { return Ok(raw.to_owned()) };
    if raw.name_bytes().is_empty() || raw.email_bytes().is_empty() {
        return Ok(raw.to_owned());
    }
    let name = crate::log_text::decode_bytes(raw.name_bytes(), encoding);
    let email = crate::log_text::decode_bytes(raw.email_bytes(), encoding);
    let decoded = git2::Signature::new(&name, &email, &raw.when())
        .map_err(|error| git_err(LOG_OPERATION, error))?;
    mailmap.resolve_signature(&decoded).map_err(|error| git_err(LOG_OPERATION, error))
}

struct AuthorPattern {
    pattern: Regex,
    mailmap: Option<Mailmap>,
}

impl AuthorPattern {
    fn new(repo: &Repository, pattern: &str) -> Result<Self, Error> {
        let config = readable_repo_config(repo, LOG_OPERATION)?;
        let kind = optional_config(config.get_string(PATTERN_TYPE_KEY), LOG_OPERATION)?;
        let translated = match kind.as_deref() {
            None | Some("default") => {
                let extended =
                    optional_config(config.get_bool(EXTENDED_PATTERN_KEY), LOG_OPERATION)?;
                posix_pattern(pattern, extended == Some(true))
            }
            Some("basic") => posix_pattern(pattern, false),
            Some("extended") => posix_pattern(pattern, true),
            Some("fixed") => regex::escape(pattern),
            Some("perl") => pattern.to_owned(),
            Some(_) => return Err(Error::Validation { reason: UNKNOWN_PATTERN_TYPE.to_owned() }),
        };
        let pattern = Regex::new(&translated)
            .map_err(|error| Error::Git { operation: LOG_OPERATION, detail: error.to_string() })?;
        Ok(Self { pattern, mailmap: log_mailmap(repo)? })
    }

    fn matches(&self, repo: &Repository, replace: &ReplaceMap, oid: Oid) -> Result<bool, Error> {
        let commit = repo
            .find_commit(replace.resolve(oid))
            .map_err(|error| git_err(LOG_OPERATION, error))?;
        let author = log_author(&commit, self.mailmap.as_ref())?;
        let identity = [author.name_bytes(), b" <", author.email_bytes(), b">"].concat();
        Ok(self.pattern.is_match(&identity))
    }
}

fn posix_pattern(pattern: &str, extended: bool) -> String {
    let mut translated = String::with_capacity(pattern.len());
    let mut rest = pattern.chars();
    let mut starts_branch = true;
    while let Some(first) = rest.next() {
        let escaped = first == ESCAPE;
        let Some(symbol) = (if escaped { rest.next() } else { Some(first) }) else {
            translated.push(ESCAPE);
            break;
        };
        let operator = match symbol {
            '(' | ')' | '{' | '}' | '|' | '+' | '?' => escaped != extended,
            '*' => !escaped && (extended || !starts_branch),
            '^' => !escaped && (extended || starts_branch),
            '$' => !escaped && (extended || ends_branch(rest.clone())),
            '.' | '[' => !escaped,
            '<' | '>' | 'w' | 'W' | 's' | 'S' | 'b' | 'B' | '1'..='9' => escaped,
            _ => false,
        };
        starts_branch = operator && matches!(symbol, '(' | '|' | '^');
        match symbol {
            _ if !operator => {
                translated.push_str(&regex::escape(&symbol.to_string()));
            }
            '[' => push_bracket(&mut translated, &mut rest),
            '<' => translated.push_str(WORD_START),
            '>' => translated.push_str(WORD_END),
            _ => {
                if symbol.is_ascii_alphanumeric() {
                    translated.push(ESCAPE);
                }
                translated.push(symbol);
            }
        }
    }
    translated
}

fn ends_branch(mut rest: std::str::Chars<'_>) -> bool {
    matches!((rest.next(), rest.next()), (None, _) | (Some(ESCAPE), Some(')' | '|')))
}

fn push_bracket(translated: &mut String, rest: &mut std::str::Chars<'_>) {
    translated.push('[');
    if rest.as_str().starts_with('^') {
        translated.extend(rest.next());
    }
    let mut empty = true;
    while let Some(symbol) = rest.next() {
        if symbol == ']' && !empty {
            translated.push(symbol);
            return;
        }
        empty = false;
        if symbol == '['
            && let Some(class) = character_class(rest.as_str())
        {
            translated.push(symbol);
            translated.push_str(class);
            *rest = rest.as_str()[class.len()..].chars();
        } else {
            if matches!(symbol, '[' | ']' | '^' | '&' | '~' | ESCAPE) {
                translated.push(ESCAPE);
            }
            translated.push(symbol);
        }
    }
}

fn character_class(rest: &str) -> Option<&str> {
    let (name, _) = rest.strip_prefix(':')?.split_once(CLASS_END)?;
    name.bytes()
        .all(|byte| byte.is_ascii_alphabetic())
        .then(|| &rest[..name.len() + 1 + CLASS_END.len()])
}
