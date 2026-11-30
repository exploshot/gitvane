use std::collections::HashMap;

use gpui::SharedString;
use shared_errors::{Error, Result};
use shared_types::{FileBlame, FileBlameLine};

use super::detail::initials;
use super::graph::timestamp_label;
use super::inspection::{
    Before, InspectionEffect, InspectionRequest, InspectionStatus, settle_failure,
};
use super::repository::LoadGate;
use super::times::{SECONDS_PER_DAY, relative_short};
use crate::copy;
use crate::theme;

#[derive(Debug, Clone, PartialEq)]
pub struct BlameCommit {
    pub sha: String,
    pub short: SharedString,
    pub author: SharedString,
    pub initials: SharedString,
    pub age: SharedString,
    pub when: SharedString,
    pub summary: SharedString,
    pub heat: f32,
    pub before: Option<Before>,
}

#[derive(Debug, Clone, PartialEq)]
struct BlameLine {
    commit: usize,
    first: bool,
    content: SharedString,
}

#[derive(Debug, Clone, Copy)]
pub struct BlameLineRef<'a> {
    pub commit: &'a BlameCommit,
    pub first: bool,
    pub content: &'a SharedString,
}

#[derive(Debug, Default)]
pub struct BlameModel {
    gate: LoadGate,
    enabled: bool,
    target: Option<Before>,
    status: InspectionStatus,
    commits: Vec<BlameCommit>,
    lines: Vec<BlameLine>,
}

fn heat_of(timestamp: i64, now: i64) -> f32 {
    let age = now.saturating_sub(timestamp).max(0);
    theme::BLAME_HEAT_STEPS
        .iter()
        .rfind(|(days, _)| age >= *days * SECONDS_PER_DAY)
        .map_or(theme::BLAME_HEAT_NEWEST_OPACITY, |(_, opacity)| *opacity)
}

fn commit_of(line: &FileBlameLine, now: i64) -> Result<BlameCommit> {
    Ok(BlameCommit {
        sha: line.sha.clone(),
        short: SharedString::from(super::rebase::short_oid(&line.sha)),
        author: SharedString::from(line.author.clone()),
        initials: SharedString::from(initials(&line.author)),
        age: SharedString::from(relative_short(line.timestamp, now)),
        when: SharedString::from(timestamp_label(line.timestamp, line.offset_minutes)?),
        summary: SharedString::from(line.summary.clone()),
        heat: heat_of(line.timestamp, now),
        before: line
            .parent_sha
            .clone()
            .zip(line.parent_path.clone())
            .map(|(revision, path)| Before { revision, path }),
    })
}

fn build(blame: FileBlame, now: i64) -> Result<(Vec<BlameCommit>, Vec<BlameLine>)> {
    let mut commits: Vec<BlameCommit> = Vec::new();
    let mut indexes: HashMap<String, usize> = HashMap::new();
    let mut lines = Vec::with_capacity(blame.lines.len());
    let mut previous: Option<usize> = None;
    for (position, line) in blame.lines.into_iter().enumerate() {
        if line.number != position + 1 {
            return Err(Error::Validation { reason: copy::BLAME_LINES_OUT_OF_ORDER.to_owned() });
        }
        let commit = match indexes.get(&line.sha).copied() {
            Some(index) => index,
            None => {
                let index = commits.len();
                commits.push(commit_of(&line, now)?);
                indexes.insert(line.sha.clone(), index);
                index
            }
        };
        lines.push(BlameLine {
            commit,
            first: previous != Some(commit),
            content: SharedString::from(line.content),
        });
        previous = Some(commit);
    }
    Ok((commits, lines))
}

impl BlameModel {
    pub fn begin(&mut self, target: Before) -> InspectionRequest {
        self.enabled = true;
        self.status = InspectionStatus::Loading;
        self.commits.clear();
        self.lines.clear();
        let request = InspectionRequest {
            generation: self.gate.begin(),
            path: target.path.clone(),
            revision: target.revision.clone(),
        };
        self.target = Some(target);
        request
    }

    pub fn disable(&mut self) {
        self.gate.begin();
        self.enabled = false;
        self.target = None;
        self.status = InspectionStatus::Closed;
        self.commits.clear();
        self.lines.clear();
    }

    pub fn apply(
        &mut self,
        generation: u64,
        outcome: Result<FileBlame>,
        now: i64,
    ) -> InspectionEffect {
        if !self.gate.admits(generation) {
            return InspectionEffect::Stale;
        }
        match outcome.and_then(|blame| build(blame, now)) {
            Ok((commits, lines)) => {
                self.commits = commits;
                self.lines = lines;
                self.status = InspectionStatus::Ready;
                InspectionEffect::Applied
            }
            Err(error) => settle_failure(&mut self.status, error),
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn status(&self) -> InspectionStatus {
        self.status
    }

    pub fn targets(&self, path: &str, revision: &str) -> bool {
        self.target
            .as_ref()
            .is_some_and(|target| target.path == path && target.revision == revision)
    }

    pub fn serves(&self, path: &str, revision: &str) -> bool {
        self.status == InspectionStatus::Ready && self.targets(path, revision)
    }

    pub fn commit(&self, sha: &str) -> Option<&BlameCommit> {
        self.commits.iter().find(|commit| commit.sha == sha)
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn at(&self, index: usize) -> Option<BlameLineRef<'_>> {
        let line = self.lines.get(index)?;
        Some(BlameLineRef {
            commit: self.commits.get(line.commit)?,
            first: line.first,
            content: &line.content,
        })
    }
}
