use std::collections::{HashMap, HashSet};

use git2::{AttrCheckFlags, AttrValue, ErrorCode, Odb, Oid, Repository};
use shared_errors::Error;
use shared_types::WorkingTreeStatus;

use super::{STATUS_BLOB_OPERATION, bytes_path, is_regular};
use crate::repository::git_err;

const FULL_SCORE: u64 = 60_000;
const LOWEST_SCORE: u64 = 30_000;
const SAME_NAME_LOWEST_SCORE: u64 = 45_000;
const CANDIDATES_PER_DESTINATION: usize = 4;
const SPAN_BYTES: u64 = 64;
const SPAN_KEYS: u32 = 107_927;
const SPAN_FACTOR: u32 = 0x61;
const SPAN_SHIFT: u32 = 7;
const SPAN_CARRY: u32 = 25;
const BINARY_PROBE_BYTES: usize = 8_000;
const DIFF_ATTRIBUTE: &str = "diff";
const SEPARATOR: u8 = b'/';

pub(super) struct Side<'a> {
    pub(super) path: &'a [u8],
    pub(super) mode: u32,
    pub(super) id: Oid,
    pub(super) content: Option<Vec<u8>>,
}

#[derive(Clone, Copy)]
struct Candidate {
    source: usize,
    destination: usize,
    score: u64,
    same_name: bool,
}

struct Matcher<'a> {
    repo: &'a Repository,
    odb: Odb<'a>,
    sources: Vec<Material<'a>>,
    destinations: Vec<Material<'a>>,
}

struct Material<'a> {
    side: &'a Side<'a>,
    size: Option<Option<u64>>,
    spans: Option<Vec<(u32, u64)>>,
}

pub(super) struct RenamePairs(Vec<Option<usize>>);

impl RenamePairs {
    pub(super) fn record(
        &self,
        removed: &[Side<'_>],
        added: &[Side<'_>],
        mut record: impl FnMut(&[u8], WorkingTreeStatus, Option<&[u8]>),
    ) {
        for (side, source) in added.iter().zip(&self.0) {
            match source {
                Some(source) => {
                    record(side.path, WorkingTreeStatus::Renamed, Some(removed[*source].path));
                }
                None => record(side.path, WorkingTreeStatus::Added, None),
            }
        }
        let renamed: HashSet<_> = self.0.iter().flatten().collect();
        for (position, side) in removed.iter().enumerate() {
            if !renamed.contains(&position) {
                record(side.path, WorkingTreeStatus::Deleted, None);
            }
        }
    }
}

pub(super) fn pair_renames(
    repo: &Repository,
    sources: &[Side<'_>],
    destinations: &[Side<'_>],
    limit: usize,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<RenamePairs, Error> {
    let mut paired = vec![None; destinations.len()];
    if sources.is_empty() || destinations.is_empty() {
        return Ok(RenamePairs(paired));
    }
    let mut used = vec![false; sources.len()];
    pair_identical(sources, destinations, &mut paired, &mut used);
    let mut matcher = Matcher {
        repo,
        odb: repo.odb().map_err(|error| git_err(STATUS_BLOB_OPERATION, error))?,
        sources: sources.iter().map(Material::new).collect(),
        destinations: destinations.iter().map(Material::new).collect(),
    };
    let unique_sources = unique_names(sources, |position| !used[position]);
    let unique_destinations = unique_names(destinations, |position| paired[position].is_none());
    let mut same_names: Vec<_> = unique_sources
        .iter()
        .filter_map(|(name, source)| Some(((*source)?, (*unique_destinations.get(name)?)?)))
        .collect();
    same_names.sort_unstable();
    for (source, destination) in same_names {
        checkpoint()?;
        if matcher.score(source, destination, SAME_NAME_LOWEST_SCORE)? >= SAME_NAME_LOWEST_SCORE {
            paired[destination] = Some(source);
            used[source] = true;
        }
    }
    let open_sources: Vec<_> = (0..sources.len()).filter(|source| !used[*source]).collect();
    let open_destinations: Vec<_> =
        (0..destinations.len()).filter(|position| paired[*position].is_none()).collect();
    if limit > 0
        && open_sources.len().saturating_mul(open_destinations.len()) > limit.saturating_mul(limit)
    {
        return Ok(RenamePairs(paired));
    }
    let mut candidates = Vec::new();
    for destination in open_destinations {
        checkpoint()?;
        let mut best: Vec<Candidate> = Vec::with_capacity(CANDIDATES_PER_DESTINATION);
        for source in &open_sources {
            let candidate = Candidate {
                source: *source,
                destination,
                score: matcher.score(*source, destination, LOWEST_SCORE)?,
                same_name: base_name(sources[*source].path)
                    == base_name(destinations[destination].path),
            };
            keep_better(&mut best, candidate);
        }
        candidates.append(&mut best);
        matcher.destinations[destination].spans = None;
    }
    candidates.sort_by_key(|candidate| std::cmp::Reverse(candidate.rank()));
    for candidate in candidates {
        if candidate.score < LOWEST_SCORE {
            break;
        }
        if paired[candidate.destination].is_none() && !used[candidate.source] {
            paired[candidate.destination] = Some(candidate.source);
            used[candidate.source] = true;
        }
    }
    Ok(RenamePairs(paired))
}

impl Candidate {
    fn rank(&self) -> (u64, bool) {
        (self.score, self.same_name)
    }
}

fn keep_better(best: &mut Vec<Candidate>, candidate: Candidate) {
    if best.len() < CANDIDATES_PER_DESTINATION {
        best.push(candidate);
        return;
    }
    let mut worst = 0;
    for position in 1..best.len() {
        if best[position].rank() < best[worst].rank() {
            worst = position;
        }
    }
    if best[worst].rank() < candidate.rank() {
        best[worst] = candidate;
    }
}

fn pair_identical(
    sources: &[Side<'_>],
    destinations: &[Side<'_>],
    paired: &mut [Option<usize>],
    used: &mut [bool],
) {
    let mut by_id: HashMap<Oid, Vec<usize>> = HashMap::new();
    for (position, source) in sources.iter().enumerate() {
        by_id.entry(source.id).or_default().push(position);
    }
    for (position, destination) in destinations.iter().enumerate() {
        let Some(identical) = by_id.get(&destination.id) else {
            continue;
        };
        let open =
            |same_name: bool| identical_source(sources, destination, identical, used, same_name);
        if let Some(source) = open(true).or_else(|| open(false)) {
            paired[position] = Some(source);
            used[source] = true;
        }
    }
}

fn identical_source(
    sources: &[Side<'_>],
    destination: &Side<'_>,
    identical: &[usize],
    used: &[bool],
    same_name: bool,
) -> Option<usize> {
    identical.iter().copied().find(|position| {
        let source = &sources[*position];
        !used[*position]
            && (source.mode == destination.mode
                || (is_regular(source.mode) && is_regular(destination.mode)))
            && (!same_name || base_name(source.path) == base_name(destination.path))
    })
}

fn unique_names<'a>(
    sides: &'a [Side<'_>],
    open: impl Fn(usize) -> bool,
) -> HashMap<&'a [u8], Option<usize>> {
    let mut names = HashMap::new();
    for (position, side) in sides.iter().enumerate().filter(|(position, _)| open(*position)) {
        names
            .entry(base_name(side.path))
            .and_modify(|known| *known = None)
            .or_insert(Some(position));
    }
    names
}

fn base_name(path: &[u8]) -> &[u8] {
    match path.iter().rposition(|byte| *byte == SEPARATOR) {
        Some(position) => &path[position + 1..],
        None => path,
    }
}

impl Matcher<'_> {
    fn score(&mut self, source: usize, destination: usize, lowest: u64) -> Result<u64, Error> {
        let (source, destination) =
            (&mut self.sources[source], &mut self.destinations[destination]);
        if !is_regular(source.side.mode) || !is_regular(destination.side.mode) {
            return Ok(0);
        }
        let (Some(old), Some(new)) = (source.size(&self.odb)?, destination.size(&self.odb)?) else {
            return Ok(0);
        };
        let larger = old.max(new);
        if new == 0 || larger * (FULL_SCORE - lowest) < (larger - old.min(new)) * FULL_SCORE {
            return Ok(0);
        }
        let copied = shared_bytes(
            source.spans(self.repo, &self.odb)?,
            destination.spans(self.repo, &self.odb)?,
        );
        Ok(copied * FULL_SCORE / larger)
    }
}

impl<'a> Material<'a> {
    fn new(side: &'a Side<'a>) -> Self {
        Self { side, size: None, spans: None }
    }

    fn size(&mut self, odb: &Odb<'_>) -> Result<Option<u64>, Error> {
        if let Some(size) = self.size {
            return Ok(size);
        }
        let size = match &self.side.content {
            Some(content) => Some(content.len() as u64),
            None => match odb.read_header(self.side.id) {
                Ok((size, _)) => Some(size as u64),
                Err(error) if error.code() == ErrorCode::NotFound => {
                    tracing::warn!(id = %self.side.id, "a renamed file is not on this computer");
                    None
                }
                Err(error) => return Err(git_err(STATUS_BLOB_OPERATION, error)),
            },
        };
        self.size = Some(size);
        Ok(size)
    }

    fn spans(&mut self, repo: &Repository, odb: &Odb<'_>) -> Result<&[(u32, u64)], Error> {
        let spans = match self.spans.take() {
            Some(spans) => spans,
            None => match &self.side.content {
                Some(content) => span_sizes(content, is_text(repo, self.side.path, content)?),
                None => {
                    let object = odb
                        .read(self.side.id)
                        .map_err(|error| git_err(STATUS_BLOB_OPERATION, error))?;
                    span_sizes(object.data(), is_text(repo, self.side.path, object.data())?)
                }
            },
        };
        Ok(self.spans.insert(spans))
    }
}

fn is_text(repo: &Repository, path: &[u8], content: &[u8]) -> Result<bool, Error> {
    if !content.contains(&b'\r') {
        return Ok(true);
    }
    let value = repo
        .get_attr_bytes(bytes_path(path), DIFF_ATTRIBUTE, AttrCheckFlags::FILE_THEN_INDEX)
        .map_err(|error| git_err(STATUS_BLOB_OPERATION, error))?;
    Ok(match AttrValue::from_bytes(value) {
        AttrValue::True => true,
        AttrValue::False => false,
        _ => !content.iter().take(BINARY_PROBE_BYTES).any(|byte| *byte == 0),
    })
}

fn span_sizes(content: &[u8], text: bool) -> Vec<(u32, u64)> {
    let mut sizes: HashMap<u32, u64> = HashMap::new();
    let (mut low, mut high) = (0_u32, 0_u32);
    let mut length = 0;
    let mut bytes = content.iter().copied().peekable();
    while let Some(byte) = bytes.next() {
        if text && byte == b'\r' && bytes.peek() == Some(&b'\n') {
            continue;
        }
        let previous = low;
        low = (low << SPAN_SHIFT) ^ (high >> SPAN_CARRY);
        high = (high << SPAN_SHIFT) ^ (previous >> SPAN_CARRY);
        low = low.wrapping_add(u32::from(byte));
        length += 1;
        if length == SPAN_BYTES || byte == b'\n' {
            *sizes.entry(span_key(low, high)).or_default() += length;
            (low, high, length) = (0, 0, 0);
        }
    }
    if length > 0 {
        *sizes.entry(span_key(low, high)).or_default() += length;
    }
    let mut sizes: Vec<_> = sizes.into_iter().collect();
    sizes.sort_unstable();
    sizes
}

fn span_key(low: u32, high: u32) -> u32 {
    low.wrapping_add(high.wrapping_mul(SPAN_FACTOR)) % SPAN_KEYS
}

fn shared_bytes(old: &[(u32, u64)], new: &[(u32, u64)]) -> u64 {
    let mut shared = 0;
    let mut remaining = new.iter().peekable();
    for (key, size) in old {
        while remaining.next_if(|(other, _)| other < key).is_some() {}
        if let Some((_, other)) = remaining.next_if(|(other, _)| other == key) {
            shared += size.min(other);
        }
    }
    shared
}
