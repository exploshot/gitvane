use std::cmp::Ordering;

use shared_types::ChangelogReport;

use super::{Listing, LoadGate};
use crate::copy;
use crate::element_ids::{RELEASE_SLUG_FROM, RELEASE_SLUG_TO};

const MISSING_VERSION_PART: u64 = 0;
const VERSION_PREFIX: char = 'v';
const BUILD_SEPARATOR: char = '+';
const PRERELEASE_SEPARATOR: char = '-';
const VERSION_SEPARATOR: char = '.';
pub const RELEASE_MINIMUM_TAGS: usize = 2;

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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReleaseAction {
    Close,
    Pick(ReleaseEnd, String),
    Build,
    Copy,
    Export,
    OpenKey(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReleaseRefusal {
    NoTags,
    TagsUnavailable,
    TagGone,
    SelectDifferent,
    Mismatch,
}

impl ReleaseRefusal {
    pub fn line(self) -> &'static str {
        match self {
            Self::NoTags => copy::RELEASE_NO_TAGS,
            Self::TagsUnavailable => copy::RELEASE_TAGS_UNAVAILABLE,
            Self::TagGone => copy::RELEASE_TAG_GONE,
            Self::SelectDifferent => copy::RELEASE_SELECT_DIFFERENT,
            Self::Mismatch => copy::RELEASE_UNAVAILABLE,
        }
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Chunk<'a> {
    Number(usize, &'a str),
    Text(&'a str),
}

fn chunks(text: &str) -> Vec<Chunk<'_>> {
    let mut rest = text;
    let mut found = Vec::new();
    while let Some(first) = rest.chars().next() {
        let digit = first.is_ascii_digit();
        let end = match rest.find(|c: char| c.is_ascii_digit() != digit) {
            Some(end) => end,
            None => rest.len(),
        };
        let (head, tail) = rest.split_at(end);
        found.push(if digit {
            let significant = head.trim_start_matches('0');
            Chunk::Number(significant.len(), significant)
        } else {
            Chunk::Text(head)
        });
        rest = tail;
    }
    found
}

pub(super) fn natural(left: &str, right: &str) -> Ordering {
    chunks(left).into_iter().cmp(chunks(right)).then_with(|| left.cmp(right))
}

type ParsedTag<'a> = (Vec<u64>, Option<&'a str>);

fn parse_tag(tag: &str) -> Option<ParsedTag<'_>> {
    let body = match tag.strip_prefix(VERSION_PREFIX) {
        Some(body) => body,
        None => tag,
    };
    let version = match body.split_once(BUILD_SEPARATOR) {
        Some((version, _)) => version,
        None => body,
    };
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

fn part_at(parts: &[u64], index: usize) -> u64 {
    match parts.get(index) {
        Some(part) => *part,
        None => MISSING_VERSION_PART,
    }
}

fn compare_parts(left: &[u64], right: &[u64]) -> Ordering {
    (0..left.len().max(right.len()))
        .map(|index| part_at(left, index).cmp(&part_at(right, index)))
        .fold(Ordering::Equal, Ordering::then)
}

fn compare_prereleases(left: Option<&str>, right: Option<&str>) -> Ordering {
    match (left, right) {
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Greater,
        (Some(_), None) => Ordering::Less,
        (Some(left), Some(right)) => natural(left, right),
    }
}

fn compare_tags(left: &str, right: &str) -> Ordering {
    match (parse_tag(left), parse_tag(right)) {
        (Some((left_parts, left_pre)), Some((right_parts, right_pre))) => {
            compare_parts(&left_parts, &right_parts)
                .then_with(|| compare_prereleases(left_pre, right_pre))
                .then_with(|| natural(left, right))
        }
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => natural(left, right),
    }
}

fn release_tags(tags: &[String]) -> Vec<String> {
    let mut sorted = tags.to_vec();
    sorted.sort_by(|left, right| compare_tags(left, right));
    sorted.dedup();
    sorted
}

fn preselect(tags: Option<&[String]>) -> (Option<String>, Option<String>) {
    match tags {
        Some(tags) => (
            tags.len().checked_sub(RELEASE_MINIMUM_TAGS).and_then(|at| tags.get(at)).cloned(),
            tags.last().cloned(),
        ),
        None => (None, None),
    }
}

#[derive(Debug, Default)]
pub struct ReleaseModel {
    open: bool,
    tags: Option<Vec<String>>,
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

    pub fn open(&mut self) {
        self.gate.begin();
        self.open = true;
        self.report = None;
        self.building = false;
        (self.from, self.to) = preselect(self.tags.as_deref());
    }

    pub fn tags(&self) -> Option<&[String]> {
        self.tags.as_deref()
    }

    pub fn set_tags(&mut self, listing: &Listing<Vec<String>>) {
        let next = match listing {
            Listing::Listed(tags) => Some(release_tags(tags)),
            Listing::Pending | Listing::Unavailable(_) => None,
        };
        if next == self.tags {
            return;
        }
        self.tags = next;
        if self.open {
            self.gate.begin();
            self.report = None;
            self.building = false;
            (self.from, self.to) = preselect(self.tags.as_deref());
        }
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

    pub fn pick(&mut self, end: ReleaseEnd, tag: String) -> Result<(), ReleaseRefusal> {
        if !self.tags.as_deref().is_some_and(|tags| tags.contains(&tag)) {
            return Err(ReleaseRefusal::TagGone);
        }
        self.gate.begin();
        self.report = None;
        self.building = false;
        let slot = match end {
            ReleaseEnd::From => &mut self.from,
            ReleaseEnd::To => &mut self.to,
        };
        *slot = Some(tag);
        Ok(())
    }

    pub fn begin_build(&mut self) -> Result<(u64, String, String), ReleaseRefusal> {
        let Some(tags) = self.tags.as_deref() else {
            return Err(ReleaseRefusal::TagsUnavailable);
        };
        if tags.len() < RELEASE_MINIMUM_TAGS {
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
