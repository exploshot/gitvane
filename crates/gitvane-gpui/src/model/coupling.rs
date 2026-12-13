use shared_types::repository_insights::{CouplingReport, CouplingUnavailableReason};

use crate::copy;
use crate::messages::MessageSeverity;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub severity: MessageSeverity,
    pub summary: String,
    pub detail: Vec<String>,
}

impl Notice {
    pub fn line(severity: MessageSeverity, summary: impl Into<String>) -> Self {
        Self { severity, summary: summary.into(), detail: Vec::new() }
    }

    pub fn warning(summary: impl Into<String>, detail: Vec<String>) -> Self {
        Self { severity: MessageSeverity::Warning, summary: summary.into(), detail }
    }
}

fn unavailable() -> Vec<Notice> {
    vec![Notice::line(MessageSeverity::Warning, copy::COUPLING_UNAVAILABLE)]
}

fn selection_limit(selected: usize, limit: usize) -> Vec<Notice> {
    vec![Notice::line(
        MessageSeverity::Warning,
        format!(
            "{}{selected}{}{limit}{}",
            copy::COUPLING_SELECTION_LEAD,
            copy::COUPLING_SELECTION_MID,
            copy::COUPLING_SELECTION_TAIL
        ),
    )]
}

fn unobserved(paths: &[String]) -> Notice {
    let noun = if paths.len() == 1 { copy::COUPLING_FILE_ONE } else { copy::COUPLING_FILE_MANY };
    Notice::warning(
        format!("{}{}{noun}", copy::COUPLING_UNOBSERVED_LEAD, paths.len()),
        paths.to_vec(),
    )
}

pub fn coupling_notices(paths: &[String], report: &CouplingReport) -> Vec<Notice> {
    match report {
        CouplingReport::Unavailable {
            reason: CouplingUnavailableReason::SelectionLimit { selected, limit },
        } => selection_limit(*selected, *limit),
        CouplingReport::Unavailable { .. } => unavailable(),
        CouplingReport::Ready { observed_paths, unobserved_paths, missing, .. } => {
            let covered = paths
                .iter()
                .all(|path| observed_paths.contains(path) || unobserved_paths.contains(path));
            if !covered {
                return unavailable();
            }
            missing
                .iter()
                .map(|relation| {
                    Notice::line(
                        MessageSeverity::Warning,
                        format!(
                            "{}{}{}{}",
                            relation.path,
                            copy::COUPLING_COMPANION_MID,
                            relation.companion,
                            copy::COUPLING_COMMIT_TAIL
                        ),
                    )
                })
                .chain((!unobserved_paths.is_empty()).then(|| unobserved(unobserved_paths)))
                .collect()
        }
    }
}
