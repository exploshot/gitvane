use std::cmp::Reverse;
use std::collections::hash_map::Entry;
use std::collections::{BinaryHeap, HashMap};
use std::sync::Arc;

use git2::{Object, ObjectType, Oid, Reference, Repository};
use serde::{Deserialize, Serialize};
use shared_errors::Error;

use crate::git_environment::{optional_config, readable_repo_config};
use crate::history_topology::{CommitGraphFile, ReplaceMap, Topology};
use crate::log_text::{abbreviation_length, unique_abbreviation};
use crate::name_rev::containing_name;
use crate::repository::{git_err, open_repository};
use crate::revision::revparse_peeled;
use crate::status::dirty_workdir_paths_until;
use crate::wildmatch::{WildOptions, wildmatch};

pub const DESCRIBE_OPERATION: &str = "describe";
const DEFAULT_REVISION: &str = "HEAD";
const TAG_REFS: &str = "refs/tags/*";
const ALL_REFS: &str = "refs/*";
const REFS_PREFIX: &[u8] = b"refs/";
const TAGS: &[u8] = b"tags/";
const MATCHABLE: [&[u8]; 3] = [TAGS, b"heads/", b"remotes/"];
const DEFAULT_CANDIDATES: u32 = 10;
const MAX_CANDIDATES: u32 = 27;
pub const DEFAULT_DIRTY_MARK: &str = "-dirty";
const MIN_ABBREVIATION: usize = 4;
const GLOB: WildOptions = WildOptions { path_name: false, fold_case: false };
const NO_NAMES: &str = "No names found, cannot describe anything.";
const LONG_WITHOUT_ABBREVIATION: &str = "options '--long' and '--abbrev=0' cannot be used together";
const DIRTY_WITH_REVISION: &str = "option '--dirty' and commit-ishes cannot be used together";
const BROKEN_WITH_REVISION: &str = "option '--broken' and commit-ishes cannot be used together";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DescribeSpec {
    pub revision: Option<String>,
    pub tags: bool,
    pub always: bool,
    pub long: bool,
    pub abbrev: Option<u32>,
    pub exact_match: bool,
    pub matching: Vec<String>,
    pub excluding: Vec<String>,
    pub dirty: Option<String>,
    pub first_parent: bool,
    pub all: bool,
    pub contains: bool,
    pub candidates: Option<u32>,
    pub broken: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DescribeOutcome {
    Described(String),
    Refused(String),
}

pub(crate) struct TagRef {
    pub(crate) short: Vec<u8>,
    pub(crate) path: String,
    pub(crate) commit: Oid,
    pub(crate) is_tag: bool,
    pub(crate) annotated: bool,
    pub(crate) date: i64,
    matchable: bool,
    label: String,
}

struct Candidate<'a> {
    label: &'a str,
    depth: usize,
    within: u32,
}

struct Node {
    flags: u32,
    parents: Vec<Oid>,
}

struct Walk<'repo> {
    repo: &'repo Repository,
    graph: Option<Arc<CommitGraphFile>>,
    replace: ReplaceMap,
    first_parent: bool,
    queue: BinaryHeap<(i64, Reverse<usize>, Oid)>,
    nodes: HashMap<Oid, Node>,
}

impl Walk<'_> {
    fn reach(&mut self, oid: Oid, flags: u32) -> Result<(), Error> {
        let order = self.nodes.len();
        match self.nodes.entry(oid) {
            Entry::Occupied(mut node) => node.get_mut().flags |= flags,
            Entry::Vacant(node) => {
                let found = Topology::load(self.repo, self.graph.as_deref(), &self.replace, oid)
                    .map_err(describe_error)?;
                self.queue.push((found.timestamp, Reverse(order), oid));
                node.insert(Node { flags, parents: found.parents });
            }
        }
        Ok(())
    }

    fn pop(&mut self) -> Option<(Oid, u32)> {
        let (_, _, oid) = self.queue.pop()?;
        self.nodes.get(&oid).map(|node| (oid, node.flags))
    }

    fn spread(&mut self, oid: Oid) -> Result<(), Error> {
        let Some(node) = self.nodes.get(&oid) else { return Ok(()) };
        let flags = node.flags;
        let followed = if self.first_parent { 1 } else { node.parents.len() };
        for parent in node.parents.iter().take(followed).copied().collect::<Vec<_>>() {
            self.reach(parent, flags)?;
        }
        Ok(())
    }

    fn all_queued_within(&self, within: u32) -> bool {
        self.queue
            .iter()
            .all(|(_, _, oid)| self.nodes.get(oid).is_some_and(|node| node.flags & within != 0))
    }
}

pub fn describe(
    repo_path: &str,
    spec: &DescribeSpec,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<DescribeOutcome, Error> {
    if spec.long && spec.abbrev == Some(0) {
        return Ok(refused(LONG_WITHOUT_ABBREVIATION));
    }
    if spec.revision.is_some() {
        if spec.dirty.is_some() {
            return Ok(refused(DIRTY_WITH_REVISION));
        }
        if spec.broken.is_some() {
            return Ok(refused(BROKEN_WITH_REVISION));
        }
    }
    let repo = open_repository(repo_path)?;
    let revision = spec.revision.as_ref().map_or(DEFAULT_REVISION, String::as_str);
    let oid = match revparse_peeled(&repo, revision, ObjectType::Commit) {
        Ok(commit) => commit.id(),
        Err(Error::RevisionNotFound { .. } | Error::RevisionInvalid { .. }) => {
            return Ok(refused(&format!("Not a valid object name {revision}")));
        }
        Err(error) => return Err(error),
    };
    let config = readable_repo_config(&repo, DESCRIBE_OPERATION)?;
    let abbreviation = abbreviation_length(&repo, &config)?;
    let refs = load_tags(&repo, spec.all, checkpoint)?;
    if spec.contains {
        return name_containing(&repo, &refs, oid, spec, abbreviation, checkpoint);
    }
    let name = match name_commit(&repo, &refs, oid, spec, abbreviation, checkpoint)? {
        DescribeOutcome::Described(name) => name,
        refusal @ DescribeOutcome::Refused(_) => return Ok(refusal),
    };
    if spec.dirty.is_none() && spec.broken.is_none() {
        return Ok(DescribeOutcome::Described(name));
    }
    let mark = match dirty_workdir_paths_until(&repo, false, true, checkpoint) {
        Ok(changed) if changed.is_empty() => None,
        Ok(_) => Some(spec.dirty.as_ref().map_or(DEFAULT_DIRTY_MARK, String::as_str)),
        Err(error) => {
            checkpoint()?;
            match &spec.broken {
                Some(mark) => Some(mark.as_str()),
                None => return Err(error),
            }
        }
    };
    Ok(DescribeOutcome::Described(match mark {
        Some(mark) => name + mark,
        None => name,
    }))
}

fn name_containing(
    repo: &Repository,
    refs: &[TagRef],
    oid: Oid,
    spec: &DescribeSpec,
    abbreviation: usize,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<DescribeOutcome, Error> {
    let tips: Vec<&TagRef> =
        refs.iter().filter(|found| spec.all || selected(found, spec)).collect();
    Ok(match containing_name(repo, &tips, oid, spec.all, checkpoint)? {
        Some(name) => DescribeOutcome::Described(name),
        None if spec.always => {
            let odb = repo.odb().map_err(describe_error)?;
            DescribeOutcome::Described(unique_abbreviation(&odb, oid, abbreviation)?)
        }
        None => refused(&format!("cannot describe '{oid}'")),
    })
}

pub(crate) fn load_tags(
    repo: &Repository,
    all: bool,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<TagRef>, Error> {
    let mut tags = Vec::new();
    let glob = if all { ALL_REFS } else { TAG_REFS };
    for reference in repo.references_glob(glob).map_err(describe_error)? {
        checkpoint()?;
        let reference = reference.map_err(describe_error)?;
        let Some(full) = reference.name_bytes().strip_prefix(REFS_PREFIX) else { continue };
        let Some(mut object) = tagged_object(repo, &reference)? else {
            tracing::warn!(tag = %String::from_utf8_lossy(full), "tag points at a missing object");
            continue;
        };
        let path = String::from_utf8_lossy(full).into_owned();
        let (short, matchable) =
            match MATCHABLE.iter().find_map(|prefix| full.strip_prefix(*prefix)) {
                Some(subject) => (subject.to_vec(), true),
                None => (full.to_vec(), false),
            };
        let is_tag = full.starts_with(TAGS);
        let annotation = object.as_tag().map(|tag| {
            let name = String::from_utf8_lossy(tag.name_bytes()).into_owned();
            (name, tag.tagger().map_or(0, |tagger| tagger.when().seconds()))
        });
        while let Some(tag) = object.as_tag() {
            let Some(next) = optional_config(tag.target(), DESCRIBE_OPERATION)? else { break };
            object = next;
        }
        let Some(found) = object.as_commit() else { continue };
        let annotated = annotation.is_some();
        let (label, date) = match annotation {
            Some((name, date)) if all => (format!("tags/{name}"), date),
            Some(named) => named,
            None if all => (path.clone(), found.time().seconds()),
            None => (String::from_utf8_lossy(&short).into_owned(), found.time().seconds()),
        };
        let commit = found.id();
        tags.push(TagRef { short, path, commit, is_tag, annotated, date, matchable, label });
    }
    tags.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(tags)
}

fn tagged_object<'repo>(
    repo: &'repo Repository,
    reference: &Reference<'repo>,
) -> Result<Option<Object<'repo>>, Error> {
    let resolved = optional_config(reference.resolve(), DESCRIBE_OPERATION)?;
    match resolved.and_then(|resolved| resolved.target()) {
        Some(target) => optional_config(repo.find_object(target, None), DESCRIBE_OPERATION),
        None => Ok(None),
    }
}

fn names_by_commit<'a>(tags: &'a [TagRef], spec: &DescribeSpec) -> HashMap<Oid, &'a TagRef> {
    let mut names: HashMap<Oid, &TagRef> = HashMap::new();
    for tag in tags.iter().filter(|tag| selected(tag, spec)) {
        let held = names.entry(tag.commit).or_insert(tag);
        let rank = |found: &TagRef| (found.annotated.then_some(found.date), found.is_tag);
        if rank(tag) > rank(held) {
            *held = tag;
        }
    }
    names
}

fn selected(found: &TagRef, spec: &DescribeSpec) -> bool {
    if spec.matching.is_empty() && spec.excluding.is_empty() {
        return true;
    }
    let matches = |pattern: &String| wildmatch(pattern.as_bytes(), &found.short, GLOB);
    found.matchable
        && !spec.excluding.iter().any(matches)
        && (spec.matching.is_empty() || spec.matching.iter().any(matches))
}

pub(crate) fn name_commit(
    repo: &Repository,
    tags: &[TagRef],
    oid: Oid,
    spec: &DescribeSpec,
    default_abbreviation: usize,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<DescribeOutcome, Error> {
    let names = names_by_commit(tags, spec);
    if names.is_empty() && !spec.always {
        return Ok(refused(NO_NAMES));
    }
    let length = match spec.abbrev {
        Some(0) => 0,
        Some(wanted) => (wanted as usize).max(MIN_ABBREVIATION),
        None => default_abbreviation,
    };
    let odb = repo.odb().map_err(describe_error)?;
    let suffixed = |name: &str, depth: usize| {
        Ok::<_, Error>(DescribeOutcome::Described(format!(
            "{name}-{depth}-g{}",
            unique_abbreviation(&odb, oid, length)?
        )))
    };
    let usable = |tag: &TagRef| spec.all || spec.tags || tag.annotated;
    if let Some(tag) = names.get(&oid).filter(|tag| usable(tag)) {
        return if spec.long {
            suffixed(&tag.label, 0)
        } else {
            Ok(DescribeOutcome::Described(tag.label.clone()))
        };
    }
    let limit = spec.candidates.map_or(DEFAULT_CANDIDATES, |limit| limit.min(MAX_CANDIDATES));
    if spec.exact_match || limit == 0 {
        return Ok(refused(&format!("no tag exactly matches '{oid}'")));
    }

    let mut walk = Walk {
        repo,
        graph: CommitGraphFile::open(repo)?,
        replace: ReplaceMap::load(repo)?,
        first_parent: spec.first_parent,
        queue: BinaryHeap::new(),
        nodes: HashMap::new(),
    };
    walk.reach(oid, 0)?;
    let mut candidates: Vec<Candidate<'_>> = Vec::new();
    let mut seen = 0;
    let mut unannotated = false;
    while let Some((current, mut flags)) = walk.pop() {
        checkpoint()?;
        if candidates.len() == limit as usize
            || (!candidates.is_empty() && candidates.len() == names.len())
        {
            walk.queue.push((i64::MAX, Reverse(0), current));
            break;
        }
        seen += 1;
        if let Some(tag) = names.get(&current) {
            if usable(tag) {
                let within = 1 << candidates.len();
                candidates.push(Candidate { label: &tag.label, depth: seen - 1, within });
                flags |= within;
                walk.reach(current, within)?;
            } else {
                unannotated = true;
            }
        }
        for candidate in &mut candidates {
            if flags & candidate.within == 0 {
                candidate.depth += 1;
            }
        }
        if walk.queue.is_empty() && covered_by_best(&candidates, flags) {
            break;
        }
        walk.spread(current)?;
    }

    let Some(best) = candidates.iter_mut().min_by_key(|candidate| candidate.depth) else {
        if spec.always {
            return Ok(DescribeOutcome::Described(match length {
                0 => oid.to_string(),
                length => unique_abbreviation(&odb, oid, length)?,
            }));
        }
        return Ok(refused(&if unannotated {
            format!(
                "No annotated tags can describe '{oid}'.\n\
                 However, there were unannotated tags: try --tags."
            )
        } else {
            format!("No tags can describe '{oid}'.\nTry --always, or create some tags.")
        }));
    };
    while let Some((current, flags)) = walk.pop() {
        checkpoint()?;
        if flags & best.within == 0 {
            best.depth += 1;
        } else if walk.all_queued_within(best.within) {
            break;
        }
        walk.spread(current)?;
    }
    if length == 0 {
        return Ok(DescribeOutcome::Described(best.label.to_owned()));
    }
    suffixed(best.label, best.depth)
}

fn covered_by_best(candidates: &[Candidate<'_>], flags: u32) -> bool {
    let Some(best) = candidates.iter().map(|candidate| candidate.depth).min() else { return false };
    candidates
        .iter()
        .filter(|candidate| candidate.depth == best)
        .all(|candidate| flags & candidate.within != 0)
}

fn refused(reason: &str) -> DescribeOutcome {
    DescribeOutcome::Refused(reason.to_owned())
}

pub(crate) fn describe_error(error: git2::Error) -> Error {
    git_err(DESCRIBE_OPERATION, error)
}
