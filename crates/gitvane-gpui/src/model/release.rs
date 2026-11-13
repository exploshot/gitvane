use std::cmp::Ordering;

use shared_types::ChangelogReport;

use super::LoadGate;
use crate::copy;
use crate::element_ids::{RELEASE_SLUG_FROM, RELEASE_SLUG_TO};

const MISSING_VERSION_PART: u64 = 0;
const VERSION_PREFIX: char = 'v';
const BUILD_SEPARATOR: char = '+';
const PRERELEASE_SEPARATOR: char = '-';
const VERSION_SEPARATOR: char = '.';
const RANGE_MINIMUM_TAGS: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseEnd {
    From,
    To,
}

impl ReleaseEnd {
    pub fn slug(self) -> &'static str {
        match self {
            Self::From => RELEASE_SLUG_FROM,
            Self::To => RELEASE_SLUG_TO,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseAction {
    Close,
    Pick(ReleaseEnd, usize),
    Build,
    Copy,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseRefusal {
    NoTags,
    SelectDifferent,
    Mismatch,
}

impl ReleaseRefusal {
    pub fn line(self) -> &'static str {
        match self {
            Self::NoTags => copy::RELEASE_NO_TAGS,
            Self::SelectDifferent => copy::RELEASE_SELECT_DIFFERENT,
            Self::Mismatch => copy::RELEASE_UNAVAILABLE,
        }
    }
}

type ParsedTag<'a> = (Vec<u64>, Option<&'a str>);

fn parse_tag(tag: &str) -> Option<ParsedTag<'_>> {
    let body = tag.strip_prefix(VERSION_PREFIX).or(Some(tag))?;
    let (version, _) = body.split_once(BUILD_SEPARATOR).or(Some((body, "")))?;
    let (numbers, prerelease) = match version.split_once(PRERELEASE_SEPARATOR) {
        Some((numbers, prerelease)) => (numbers, Some(prerelease)),
        None => (version, None),
    };
    let parts = numbers
        .split(VERSION_SEPARATOR)
        .map(|part| part.parse::<u64>().ok())
        .collect::<Option<Vec<u64>>>()?;
    Some((parts, prerelease))
}

fn compare_parts(left: &[u64], right: &[u64]) -> Ordering {
    (0..left.len().max(right.len()))
        .map(|index| {
            left.get(index)
                .copied()
                .or(Some(MISSING_VERSION_PART))
                .cmp(&right.get(index).copied().or(Some(MISSING_VERSION_PART)))
        })
        .fold(Ordering::Equal, Ordering::then)
}

fn compare_tags(left: &str, right: &str) -> Ordering {
    match (parse_tag(left), parse_tag(right)) {
        (Some((left_parts, left_pre)), Some((right_parts, right_pre))) => {
            compare_parts(&left_parts, &right_parts)
                .then_with(|| right_pre.is_some().cmp(&left_pre.is_some()))
                .then_with(|| left.cmp(right))
        }
        _ => left.cmp(right),
    }
}

pub fn release_tags(tags: &[String]) -> Vec<String> {
    let mut sorted = tags.to_vec();
    sorted.sort_by(|left, right| compare_tags(left, right));
    sorted.dedup();
    sorted
}

#[derive(Debug, Default)]
pub struct ReleaseModel {
    open: bool,
    from: Option<String>,
    to: Option<String>,
    report: Option<ChangelogReport>,
    building: bool,
    gate: LoadGate,
}

impl ReleaseModel {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, tags: &[String]) {
        self.gate.begin();
        self.open = true;
        self.report = None;
        self.building = false;
        self.from = tags.len().checked_sub(RANGE_MINIMUM_TAGS).and_then(|at| tags.get(at)).cloned();
        self.to = tags.last().cloned();
    }

    pub fn close(&mut self) {
        self.gate.begin();
        self.open = false;
        self.report = None;
        self.building = false;
    }

    pub fn building(&self) -> bool {
        self.building
    }

    pub fn report(&self) -> Option<&ChangelogReport> {
        self.report.as_ref()
    }

    pub fn selected(&self, end: ReleaseEnd) -> Option<&str> {
        match end {
            ReleaseEnd::From => self.from.as_deref(),
            ReleaseEnd::To => self.to.as_deref(),
        }
    }

    pub fn pick(&mut self, end: ReleaseEnd, tag: &str) {
        self.gate.begin();
        self.report = None;
        self.building = false;
        let slot = match end {
            ReleaseEnd::From => &mut self.from,
            ReleaseEnd::To => &mut self.to,
        };
        *slot = Some(tag.to_owned());
    }

    pub fn begin_build(
        &mut self,
        tags: &[String],
    ) -> Result<(u64, String, String), ReleaseRefusal> {
        if tags.len() < RANGE_MINIMUM_TAGS {
            return Err(ReleaseRefusal::NoTags);
        }
        let (Some(from), Some(to)) = (self.from.clone(), self.to.clone()) else {
            return Err(ReleaseRefusal::SelectDifferent);
        };
        if from == to || !tags.contains(&from) || !tags.contains(&to) {
            return Err(ReleaseRefusal::SelectDifferent);
        }
        self.report = None;
        self.building = true;
        Ok((self.gate.begin(), from, to))
    }

    pub fn settle(&mut self, generation: u64) -> bool {
        if !self.gate.admits(generation) {
            return false;
        }
        self.building = false;
        true
    }

    pub fn accept(&mut self, report: ChangelogReport) -> Result<(), ReleaseRefusal> {
        let matches_range = self.from.as_deref() == Some(report.from_ref.as_str())
            && self.to.as_deref() == Some(report.to_ref.as_str());
        if !matches_range {
            return Err(ReleaseRefusal::Mismatch);
        }
        self.report = Some(report);
        Ok(())
    }
}
