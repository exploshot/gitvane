use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;

use git2::{Commit, ErrorCode, Mailmap, ObjectType, Oid, Repository};
use regex::bytes::Regex;
use shared_errors::Error;

use crate::git_environment::optional_config;
use crate::graph_pages::{LogFilter, validate_log_filter};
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LogOrder {
    Dated,
    Topological,
    Unwalked,
}

impl LogOrder {
    pub(crate) fn for_graph(graph: bool) -> Self {
        if graph { Self::Topological } else { Self::Dated }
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

#[derive(Clone, Copy)]
pub(crate) enum Scan {
    Continue,
    Stop,
}

pub(crate) struct DrawnCommit {
    pub(crate) oid: Oid,
    pub(crate) parents: Vec<Oid>,
    pub(crate) drawn_parents: Vec<String>,
}

pub(crate) fn walk_log<F, V>(
    repo: &Repository,
    range: &LogRange<'_>,
    checkpoint: &mut F,
    mut visit: V,
) -> Result<(), Error>
where
    F: FnMut() -> Result<(), Error>,
    V: FnMut(Oid, i64, Vec<Oid>) -> Result<Scan, Error>,
{
    let mut walker = LogWalker::new(repo, range)?;
    let LogRange { mut skip, mut count, .. } = *range;
    let mut emit = |walker: &LogWalker<'_>, oid: Oid| -> Result<Scan, Error> {
        if count == Some(0) {
            return Ok(Scan::Stop);
        }
        if !walker.selects(oid)? {
            return Ok(Scan::Continue);
        }
        if skip > 0 {
            skip -= 1;
            return Ok(Scan::Continue);
        }
        let commit = walker.commit(oid)?;
        let scan = visit(oid, commit.time, commit.parents.clone())?;
        count = count.map(|left| left - 1);
        Ok(if count == Some(0) { Scan::Stop } else { scan })
    };
    if range.order == LogOrder::Topological || !range.hidden.is_empty() {
        for oid in walker.limited(range.order, checkpoint)? {
            if let Scan::Stop = emit(&walker, oid)? {
                break;
            }
        }
        return Ok(());
    }
    while let Some((oid, time)) = walker.pop()? {
        checkpoint()?;
        if walker.is_expired(time) {
            continue;
        }
        walker.simplify(oid)?;
        if range.order == LogOrder::Dated {
            walker.enqueue_parents(oid)?;
        }
        if let Scan::Stop = emit(&walker, oid)? {
            break;
        }
    }
    Ok(())
}

pub(crate) fn drawn_commits(
    repo: &Repository,
    range: &LogRange<'_>,
) -> Result<Vec<DrawnCommit>, Error> {
    let mut walker = LogWalker::new(repo, range)?;
    let mut drawn = Vec::new();
    for oid in walker.limited(LogOrder::Topological, &mut || Ok(()))? {
        if range.count == Some(drawn.len()) {
            break;
        }
        if !walker.selects(oid)? {
            continue;
        }
        let parents = walker.changed_parents(oid)?;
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
    parents: Vec<Oid>,
    queued: bool,
    unchanged: bool,
}

struct LogWalker<'a> {
    repo: &'a Repository,
    paths: &'a [String],
    since: Option<i64>,
    until: Option<i64>,
    author: Option<AuthorPattern>,
    commits: HashMap<Oid, WalkedCommit>,
    excluded: HashSet<Oid>,
    bottom: HashSet<Oid>,
    queue: BinaryHeap<(i64, Reverse<usize>, Oid)>,
    included_in_queue: usize,
    entries: HashMap<Oid, PathEntries>,
}

impl<'a> LogWalker<'a> {
    fn new(repo: &'a Repository, range: &LogRange<'a>) -> Result<Self, Error> {
        validate_log_filter(range.filter)?;
        let bottom = resolve_commits(repo, range.hidden)?;
        let positive = if range.positive.is_empty() && range.hidden.is_empty() {
            resolve_commits(repo, &[DEFAULT_LOG_REVISION.to_owned()])?
        } else {
            resolve_commits(repo, range.positive)?
        };
        let author = range.filter.author.as_deref();
        let mut walker = Self {
            repo,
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
        };
        for oid in positive.iter().chain(&bottom) {
            walker.enqueue(*oid)?;
        }
        for oid in bottom {
            let parents = walker.commit(oid)?.parents.clone();
            for parent in parents {
                walker.exclude(parent);
            }
        }
        Ok(walker)
    }

    fn commit(&self, oid: Oid) -> Result<&WalkedCommit, Error> {
        self.commits.get(&oid).ok_or_else(lost_commit)
    }

    fn is_expired(&self, time: i64) -> bool {
        self.since.is_some_and(|since| time < since)
    }

    fn enqueue(&mut self, oid: Oid) -> Result<(), Error> {
        if self.commits.contains_key(&oid) {
            return Ok(());
        }
        let included = !self.excluded.contains(&oid);
        let commit = match self.repo.find_commit(oid) {
            Ok(commit) => commit,
            Err(error) if error.code() == ErrorCode::NotFound && !included => return Ok(()),
            Err(error) => return Err(git_err(LOG_OPERATION, error)),
        };
        let time = commit.time().seconds();
        self.queue.push((time, Reverse(self.commits.len()), oid));
        let parents = commit.parent_ids().collect();
        self.commits.insert(oid, WalkedCommit { time, parents, queued: true, unchanged: false });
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
        let Some((time, _, oid)) = self.queue.pop() else { return Ok(None) };
        self.commits.get_mut(&oid).ok_or_else(lost_commit)?.queued = false;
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

    fn limited<F>(&mut self, order: LogOrder, checkpoint: &mut F) -> Result<Vec<Oid>, Error>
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
                    && self.queue.peek().is_some_and(|(newest, _, _)| oldest > *newest);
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
        if order == LogOrder::Topological { self.topological(&listed) } else { Ok(listed) }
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
        let commit = self.commits.get_mut(&oid).ok_or_else(lost_commit)?;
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
            .find_commit(oid)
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
        self.author.as_ref().map_or(Ok(true), |author| author.matches(self.repo, oid))
    }

    fn changed_parents(&self, oid: Oid) -> Result<Vec<Oid>, Error> {
        let mut parents = Vec::new();
        for parent in &self.commit(oid)?.parents {
            if let Some(changed) = self.nearest_change(*parent)?
                && !parents.contains(&changed)
            {
                parents.push(changed);
            }
        }
        Ok(parents)
    }

    fn nearest_change(&self, mut oid: Oid) -> Result<Option<Oid>, Error> {
        while !self.excluded.contains(&oid) {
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

fn resolve_commits(repo: &Repository, references: &[String]) -> Result<Vec<Oid>, Error> {
    let mut commits = Vec::new();
    for reference in references {
        let target = repo
            .revparse_single(reference)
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
    let config = repo.config().map_err(|error| git_err(LOG_OPERATION, error))?;
    if optional_config(config.get_bool(MAILMAP_KEY), LOG_OPERATION)? == Some(false) {
        return Ok(None);
    }
    repo.mailmap().map(Some).map_err(|error| git_err(LOG_OPERATION, error))
}

pub(crate) fn log_author(
    commit: &Commit<'_>,
    mailmap: Option<&Mailmap>,
) -> Result<git2::Signature<'static>, Error> {
    match mailmap {
        Some(mailmap) => {
            commit.author_with_mailmap(mailmap).map_err(|error| git_err(LOG_OPERATION, error))
        }
        None => Ok(commit.author().to_owned()),
    }
}

struct AuthorPattern {
    pattern: Regex,
    mailmap: Option<Mailmap>,
}

impl AuthorPattern {
    fn new(repo: &Repository, pattern: &str) -> Result<Self, Error> {
        let config = repo.config().map_err(|error| git_err(LOG_OPERATION, error))?;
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

    fn matches(&self, repo: &Repository, oid: Oid) -> Result<bool, Error> {
        let commit = repo.find_commit(oid).map_err(|error| git_err(LOG_OPERATION, error))?;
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
