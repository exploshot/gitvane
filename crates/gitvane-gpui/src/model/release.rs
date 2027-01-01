use shared_types::{ChangelogReport, compare_tags};

use super::{Listing, LoadGate};
use crate::copy;

pub const RELEASE_MINIMUM_TAGS: usize = 2;

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ReleaseEnd {
        From => ("from",),
        To => ("to",),
    }
    slug: &'static str = 0;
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

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ReleaseRefusal {
        NoTags => (copy::RELEASE_NO_TAGS.as_str(),),
        TagsUnavailable => (copy::RELEASE_TAGS_UNAVAILABLE.as_str(),),
        TagGone => (copy::RELEASE_TAG_GONE.as_str(),),
        SelectDifferent => (copy::RELEASE_SELECT_DIFFERENT.as_str(),),
        Mismatch => (copy::RELEASE_UNAVAILABLE.as_str(),),
    }
    line: &'static str = 0;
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
        self.open = true;
        if self.report.is_none() && !self.building {
            (self.from, self.to) = preselect(self.tags.as_deref());
        }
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
        self.gate.begin();
        self.report = None;
        self.building = false;
        (self.from, self.to) = preselect(self.tags.as_deref());
    }

    pub fn close(&mut self) {
        self.open = false;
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
