use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use gpui::SharedString;
use shared_errors::{Error, Result};
use shared_types::{FileBlame, FileBlameLine};

use super::detail::initials;
use super::diff_syntax::{Emphasis, syntax_language, text_emphases};
use super::graph::timestamp_label;
use super::inspection::{
    Before, InspectionEffect, InspectionRequest, InspectionStatus, settle_failure,
};
use super::repository::LoadGate;
use super::times::{SECONDS_PER_DAY, relative_short};
use crate::atoms::AvatarSource;
use crate::copy;
use crate::theme;

#[derive(Debug, Clone, PartialEq)]
pub struct BlameCommit {
    pub sha: String,
    pub short: SharedString,
    pub author: SharedString,
    pub email: SharedString,
    pub initials: SharedString,
    pub age: SharedString,
    pub when: SharedString,
    pub summary: SharedString,
    pub heat: f32,
    pub before: Option<Before>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct BlameLine {
    pub number: u32,
    pub commit: Rc<BlameCommit>,
    pub first: bool,
    pub content: SharedString,
    pub emphasis: Emphasis,
}

impl BlameLine {
    pub fn picture(
        &self,
        segment_start: bool,
        lookup: &dyn Fn(&str) -> Option<AvatarSource>,
    ) -> Option<AvatarSource> {
        (self.first || segment_start).then(|| lookup(&self.commit.email)).flatten()
    }
}

#[derive(Debug, Clone, Default)]
pub struct BlameModel {
    gate: LoadGate,
    target: Option<Before>,
    status: InspectionStatus,
    lines: Rc<[BlameLine]>,
}

fn heat_of(timestamp: i64, now: i64) -> f32 {
    let age = now.saturating_sub(timestamp).max(0);
    theme::BLAME_HEAT_STEPS
        .iter()
        .rfind(|(days, _)| age >= *days * SECONDS_PER_DAY)
        .map_or(theme::BLAME_HEAT_NEWEST_OPACITY, |(_, opacity)| *opacity)
}

fn commit_of(line: &FileBlameLine, now: i64) -> Result<BlameCommit> {
    let author = match line.before_history {
        true => copy::BLAME_BEFORE_HISTORY.as_str(),
        false => &line.author,
    };
    Ok(BlameCommit {
        sha: line.sha.clone(),
        short: SharedString::from(super::rebase::short_oid(&line.sha)),
        author: SharedString::from(author.to_owned()),
        email: SharedString::from(line.author_email.clone()),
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

fn build(blame: FileBlame, now: i64) -> Result<Vec<BlameLine>> {
    let mut commits: HashMap<String, Rc<BlameCommit>> = HashMap::new();
    let mut lines: Vec<BlameLine> = Vec::with_capacity(blame.lines.len());
    let emphases = text_emphases(
        syntax_language(&blame.path),
        blame.lines.iter().map(|line| line.content.as_str()),
    );
    for (position, (line, emphasis)) in blame.lines.into_iter().zip(emphases).enumerate() {
        if line.number != position + 1 {
            return Err(Error::Validation { reason: copy::BLAME_LINES_OUT_OF_ORDER.to_owned() });
        }
        let commit = match commits.get(&line.sha) {
            Some(commit) => Rc::clone(commit),
            None => {
                let commit = Rc::new(commit_of(&line, now)?);
                commits.insert(line.sha.clone(), Rc::clone(&commit));
                commit
            }
        };
        let first = lines.last().is_none_or(|previous| previous.commit.sha != commit.sha);
        lines.push(BlameLine {
            number: u32::try_from(line.number).map_err(|_| Error::Validation {
                reason: copy::BLAME_LINE_NUMBER_OVERFLOW.to_owned(),
            })?,
            commit,
            first,
            content: SharedString::from(line.content),
            emphasis,
        });
    }
    Ok(lines)
}

impl BlameModel {
    pub fn begin(&mut self, target: Before) -> InspectionRequest {
        self.status = InspectionStatus::Loading;
        self.lines = Rc::default();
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
        self.target = None;
        self.status = InspectionStatus::Closed;
        self.lines = Rc::default();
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
            Ok(lines) => {
                self.lines = lines.into();
                self.status = InspectionStatus::Ready;
                InspectionEffect::Applied
            }
            Err(error) => settle_failure(&mut self.status, error),
        }
    }

    pub fn enabled(&self) -> bool {
        self.status != InspectionStatus::Closed
    }

    pub fn target(&self) -> Option<&Before> {
        self.target.as_ref()
    }

    pub fn targets(&self, path: &str, revision: &str) -> bool {
        self.target
            .as_ref()
            .is_some_and(|target| target.path == path && target.revision == revision)
    }

    pub fn ready(&self) -> bool {
        self.status == InspectionStatus::Ready
    }

    pub fn commit(&self, sha: &str) -> Option<&BlameCommit> {
        self.lines.iter().find(|line| line.commit.sha == sha).map(|line| Rc::as_ref(&line.commit))
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn line(&self, number: u32) -> Option<&BlameLine> {
        self.lines.get((number as usize).checked_sub(1)?)
    }

    pub fn visible(&self, window: Range<usize>) -> &[BlameLine] {
        let end = window.end.min(self.lines.len());
        &self.lines[window.start.min(end)..end]
    }
}
