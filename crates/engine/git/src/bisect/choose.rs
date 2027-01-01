use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};

use git2::{Oid, Repository};
use shared_errors::Error;
use text_sources::copy;

use super::paths::Paths;
use super::read::{BisectRangeQuery, READ_OPERATION};
use crate::graph_pages::LogFilter;
use crate::log_walk::{LogOrder, LogRange, LogWalker};
use crate::repository::git_err;
use crate::validation::canonical_oid;

const LOST_COMMIT: &str = "bisect walk lost a commit";
const HALF_TOLERANCE: u32 = 1024;
const RANDOM_MULTIPLIER: u32 = 1_103_515_245;
const RANDOM_INCREMENT: u32 = 12_345;
const RANDOM_SHIFT: u32 = 16;
const RANDOM_MODULUS: u32 = 32_768;

pub(super) struct Choice {
    pub next: Option<Oid>,
    pub all: u32,
    pub reaches: u32,
    pub steps: u32,
    pub tried: Vec<Oid>,
}

struct Node {
    oid: Oid,
    parents: Vec<usize>,
    changed: bool,
    weight: Option<u32>,
}

pub(super) fn commits(
    repo: &Repository,
    query: &BisectRangeQuery<'_>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<Oid>, Error> {
    let checked = bounded(checkpoint);
    checked()?;
    Ok(nodes(repo, query, &checked)?
        .into_iter()
        .filter(|node| node.changed)
        .map(|node| node.oid)
        .collect())
}

fn nodes(
    repo: &Repository,
    query: &BisectRangeQuery<'_>,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<Node>, Error> {
    canonical_oid(query.bad, copy::INVALID_RANGE_GIT_ENGINE)?;
    let good: HashSet<Oid> = query
        .good
        .iter()
        .map(|oid| canonical_oid(oid, copy::INVALID_RANGE_GIT_ENGINE))
        .collect::<Result<_, _>>()?;
    super::validate_bisect_paths(query.paths)?;
    let positive = [query.bad.to_owned()];
    let filter = LogFilter::default();
    let range = LogRange {
        positive: &positive,
        hidden: query.good,
        filter: &filter,
        order: LogOrder::Dated,
        skip: 0,
        count: None,
    };
    let mut check = || checkpoint();
    let mut walker = LogWalker::new_first_parent(repo, &range, query.first_parent, &mut check)?;
    let mut records = Vec::new();
    while let Some(record) = walker.next_record(&mut check)? {
        records.push(record);
    }
    let paths = Paths::new(query.paths)?;
    let included: HashSet<_> = records.iter().map(|record| record.0).collect();
    let mut simplified = HashMap::new();
    for (oid, _, parents) in &records {
        checkpoint()?;
        let (parents, changed) = simplify(repo, *oid, parents, &good, &included, &paths)?;
        simplified.insert(*oid, (parents, changed));
    }
    let bad = canonical_oid(query.bad, copy::INVALID_RANGE_GIT_ENGINE)?;
    let mut pending = vec![bad];
    let mut reachable = HashSet::new();
    while let Some(oid) = pending.pop() {
        if included.contains(&oid) && reachable.insert(oid) {
            let (parents, _) = simplified.get(&oid).ok_or_else(lost_commit)?;
            pending.extend(parents);
        }
    }
    records.retain(|record| reachable.contains(&record.0));
    let indices: HashMap<_, _> =
        records.iter().enumerate().map(|(index, record)| (record.0, index)).collect();
    records
        .into_iter()
        .map(|(oid, _, _)| {
            let (parents, changed) = simplified.remove(&oid).ok_or_else(lost_commit)?;
            let parents = parents
                .into_iter()
                .filter(|oid| reachable.contains(oid))
                .map(|oid| indices.get(&oid).copied().ok_or_else(lost_commit))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(Node { oid, parents, changed, weight: None })
        })
        .collect()
}

fn simplify(
    repo: &Repository,
    oid: Oid,
    parents: &[Oid],
    good: &HashSet<Oid>,
    included: &HashSet<Oid>,
    paths: &Paths,
) -> Result<(Vec<Oid>, bool), Error> {
    if paths.is_empty() {
        return Ok((parents.to_vec(), true));
    }
    let commit = repo.find_commit(oid).map_err(|error| git_err(READ_OPERATION, error))?;
    let tree = commit.tree().map_err(|error| git_err(READ_OPERATION, error))?;
    let mut changed = parents.is_empty() && paths.changed(repo, None, &tree)?;
    for parent in parents {
        let old = repo
            .find_commit(*parent)
            .and_then(|commit| commit.tree())
            .map_err(|error| git_err(READ_OPERATION, error))?;
        if paths.changed(repo, Some(&old), &tree)? {
            changed = true;
        } else if included.contains(parent) || good.contains(parent) {
            return Ok((vec![*parent], false));
        }
    }
    Ok((parents.to_vec(), changed))
}

pub(super) fn choose(
    repo: &Repository,
    query: &BisectRangeQuery<'_>,
    skipped: &[Oid],
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<Choice, Error> {
    let checked = bounded(checkpoint);
    let checkpoint: &dyn Fn() -> Result<(), Error> = &checked;
    checkpoint()?;
    let mut nodes = nodes(repo, query, checkpoint)?;
    let all = u32::try_from(nodes.iter().filter(|node| node.changed).count())
        .map_err(|error| Error::Git { operation: READ_OPERATION, detail: error.to_string() })?;
    let steps = steps(all);
    let mut choice = Choice { next: None, all, reaches: 0, steps, tried: Vec::new() };
    for node in &mut nodes {
        if node.parents.is_empty() {
            node.weight = Some(u32::from(node.changed));
        }
    }
    for index in (0..nodes.len()).rev() {
        if nodes[index].parents.len() > 1 {
            checkpoint()?;
            let reaches = distance(&nodes, index, checkpoint)?;
            nodes[index].weight = Some(reaches);
            if skipped.is_empty() && nodes[index].changed && halfway(reaches, all) {
                choice.next = Some(nodes[index].oid);
                choice.reaches = reaches;
                return Ok(choice);
            }
        }
    }
    loop {
        let mut pending = false;
        let mut progressed = false;
        for index in (0..nodes.len()).rev() {
            checkpoint()?;
            if nodes[index].weight.is_some() {
                continue;
            }
            pending = true;
            let parent = nodes[index].parents.iter().find_map(|parent| nodes[*parent].weight);
            if let Some(weight) = parent {
                progressed = true;
                let reaches = weight + u32::from(nodes[index].changed);
                nodes[index].weight = Some(reaches);
                if skipped.is_empty() && nodes[index].changed && halfway(reaches, all) {
                    choice.next = Some(nodes[index].oid);
                    choice.reaches = reaches;
                    return Ok(choice);
                }
            }
        }
        if !pending {
            break;
        }
        checkpoint()?;
        if !progressed {
            return Err(lost_commit());
        }
    }
    let mut ranked = Vec::new();
    for node in nodes.iter().rev().filter(|node| node.changed) {
        let reaches = node.weight.ok_or_else(lost_commit)?;
        ranked.push((node.oid, reaches, reaches.min(all - reaches)));
    }
    if skipped.is_empty() {
        ranked.sort_by_key(|(_, _, score)| Reverse(*score));
    } else {
        ranked.sort_by_key(|(oid, _, score)| (Reverse(*score), *oid));
    }
    let Some((_, reaches, _)) = ranked.first() else { return Ok(choice) };
    choice.reaches = *reaches;
    let skipped_set: HashSet<Oid> = skipped.iter().copied().collect();
    if ranked.first().is_some_and(|(oid, _, _)| !skipped_set.contains(oid)) {
        choice.next = ranked.first().map(|(oid, _, _)| *oid);
        return Ok(choice);
    }
    let mut available = Vec::new();
    for (oid, _, _) in ranked {
        if skipped_set.contains(&oid) {
            choice.tried.push(oid);
        } else {
            available.push(oid);
        }
    }
    if !available.is_empty() {
        let count = u32::try_from(available.len())
            .map_err(|error| Error::Git { operation: READ_OPERATION, detail: error.to_string() })?;
        let random = (count.wrapping_mul(RANDOM_MULTIPLIER).wrapping_add(RANDOM_INCREMENT)
            >> RANDOM_SHIFT)
            % RANDOM_MODULUS;
        let index = (u64::from(count) * u64::from(random) / u64::from(RANDOM_MODULUS))
            * u64::from(square_root(random))
            / u64::from(square_root(RANDOM_MODULUS));
        let mut index = usize::try_from(index)
            .map_err(|error| Error::Git { operation: READ_OPERATION, detail: error.to_string() })?;
        let bad = canonical_oid(query.bad, copy::INVALID_RANGE_GIT_ENGINE)?;
        if available.get(index) == Some(&bad) && index > 0 {
            index -= 1;
        }
        choice.next = Some(*available.get(index).ok_or_else(lost_commit)?);
    }
    Ok(choice)
}

fn distance(
    nodes: &[Node],
    index: usize,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<u32, Error> {
    let mut pending = vec![index];
    let mut seen = HashSet::new();
    let mut count = 0;
    while let Some(index) = pending.pop() {
        if seen.insert(index) {
            checkpoint()?;
            count += u32::from(nodes[index].changed);
            pending.extend(&nodes[index].parents);
        }
    }
    Ok(count)
}

fn halfway(reaches: u32, all: u32) -> bool {
    let difference = (u64::from(reaches) * 2).abs_diff(u64::from(all));
    difference <= 1 || difference < u64::from(all / HALF_TOLERANCE)
}

fn steps(all: u32) -> u32 {
    if all < 3 {
        return 0;
    }
    let exponent = all.ilog2();
    let power = 1_u64 << exponent;
    if power < 3 * (u64::from(all) - power) { exponent } else { exponent - 1 }
}

fn square_root(value: u32) -> u32 {
    if value == 0 {
        return 0;
    }
    let mut current = value as f32;
    loop {
        let next = (current + value as f32 / current) / 2.0;
        let difference = (next - current).abs();
        current = next;
        if difference < 0.5 {
            return current as u32;
        }
    }
}

fn lost_commit() -> Error {
    Error::Git { operation: READ_OPERATION, detail: LOST_COMMIT.to_owned() }
}

fn bounded(checkpoint: &dyn Fn() -> Result<(), Error>) -> impl Fn() -> Result<(), Error> + '_ {
    let deadline = crate::programs::PROCESS_LIMIT
        .get()
        .map(|limit| crate::scan_checkpoint::deadline_only(limit, READ_OPERATION));
    move || {
        checkpoint()?;
        if let Some(deadline) = &deadline {
            deadline()?;
        }
        Ok(())
    }
}
