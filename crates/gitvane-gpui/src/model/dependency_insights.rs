use gitvane_core::dependency_local::{
    DependencyDiffSummary, DependencyFileSummary, is_dependency_source,
};
use shared_types::DependencyInsightStatus;

use crate::atoms::BadgeTone;
use crate::copy;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyRowView {
    pub path: String,
    pub status: &'static str,
    pub tone: BadgeTone,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyBannerView {
    pub online: &'static str,
    pub rows: Vec<DependencyRowView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DependencyLoad {
    pub generation: u64,
    pub head: String,
    pub base: Option<String>,
    pub paths: Vec<String>,
}

#[derive(Debug, Default)]
pub struct DependencyInsightsModel {
    scope: Option<(String, Option<String>)>,
    generation: u64,
    summary: Option<DependencyDiffSummary>,
}

fn status_copy(status: Option<DependencyInsightStatus>) -> (&'static str, BadgeTone) {
    match status {
        Some(DependencyInsightStatus::Clear) => (copy::DEPENDENCY_STATUS_CLEAR, BadgeTone::Accent),
        Some(DependencyInsightStatus::Vulnerable) => {
            (copy::DEPENDENCY_STATUS_VULNERABLE, BadgeTone::Danger)
        }
        Some(DependencyInsightStatus::Unknown) => {
            (copy::DEPENDENCY_STATUS_UNKNOWN, BadgeTone::Neutral)
        }
        Some(DependencyInsightStatus::Unsupported) => {
            (copy::DEPENDENCY_STATUS_UNSUPPORTED, BadgeTone::Neutral)
        }
        Some(DependencyInsightStatus::Stale) => (copy::DEPENDENCY_STATUS_STALE, BadgeTone::Warning),
        Some(DependencyInsightStatus::Offline) => {
            (copy::DEPENDENCY_STATUS_OFFLINE, BadgeTone::Neutral)
        }
        Some(DependencyInsightStatus::Failed) => {
            (copy::DEPENDENCY_STATUS_FAILED, BadgeTone::Danger)
        }
        None => (copy::DEPENDENCY_STATUS_ABSENT, BadgeTone::Neutral),
    }
}

fn row_view(file: &DependencyFileSummary) -> DependencyRowView {
    let (status, tone) = status_copy(file.status);
    DependencyRowView {
        path: file.path.clone(),
        status,
        tone,
        summary: copy::dependency_summary_line(
            file.dependencies,
            file.advisories,
            file.status == Some(DependencyInsightStatus::Clear),
        ),
    }
}

impl DependencyInsightsModel {
    pub fn set_commit(&mut self, head: &str, parents: &[String]) {
        self.generation += 1;
        self.scope = Some((head.to_owned(), parents.first().cloned()));
        self.summary = None;
    }

    pub fn clear(&mut self) {
        self.generation += 1;
        self.scope = None;
        self.summary = None;
    }

    pub fn begin(&mut self, changed: &[String]) -> Option<DependencyLoad> {
        self.summary = None;
        let (head, base) = self.scope.clone()?;
        self.generation += 1;
        let mut paths: Vec<String> =
            changed.iter().filter(|path| is_dependency_source(path)).cloned().collect();
        paths.sort_unstable();
        paths.dedup();
        if paths.is_empty() {
            return None;
        }
        Some(DependencyLoad { generation: self.generation, head, base, paths })
    }

    pub fn apply(&mut self, generation: u64, summary: DependencyDiffSummary) -> bool {
        if generation != self.generation {
            return false;
        }
        self.summary = Some(summary);
        true
    }

    pub fn fail(&mut self, generation: u64) -> bool {
        if generation != self.generation {
            return false;
        }
        self.summary = None;
        true
    }

    pub fn view(&self, selected: &str) -> Option<DependencyBannerView> {
        let summary = self.summary.as_ref()?;
        let rows: Vec<_> =
            summary.files.iter().filter(|file| file.path == selected).map(row_view).collect();
        if rows.is_empty() {
            return None;
        }
        Some(DependencyBannerView {
            online: if summary.online {
                copy::DEPENDENCY_ONLINE_ON
            } else {
                copy::DEPENDENCY_ONLINE_OFF
            },
            rows,
        })
    }
}
