use shared_types::repository_insights::{CouplingReport, CouplingUnavailableReason};

use crate::copy;
use crate::messages::MessageSeverity;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CouplingNotice {
    pub severity: MessageSeverity,
    pub summary: String,
    pub detail: Option<String>,
}

fn warning(summary: String, detail: Option<String>) -> CouplingNotice {
    CouplingNotice { severity: MessageSeverity::Warning, summary, detail }
}

fn unavailable() -> Vec<CouplingNotice> {
    vec![warning(copy::COUPLING_UNAVAILABLE.to_owned(), None)]
}

fn selection_limit(selected: usize, limit: usize) -> Vec<CouplingNotice> {
    vec![warning(
        format!(
            "{}{selected}{}{limit}{}",
            copy::COUPLING_SELECTION_LEAD,
            copy::COUPLING_SELECTION_MID,
            copy::COUPLING_SELECTION_TAIL
        ),
        None,
    )]
}

fn unobserved(paths: &[String]) -> CouplingNotice {
    let noun = if paths.len() == 1 { copy::COUPLING_FILE_ONE } else { copy::COUPLING_FILE_MANY };
    warning(
        format!("{}{}{noun}", copy::COUPLING_UNOBSERVED_LEAD, paths.len()),
        Some(paths.join("\n")),
    )
}

pub fn coupling_notices(paths: &[String], report: &CouplingReport) -> Vec<CouplingNotice> {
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
                    warning(
                        format!(
                            "{}{}{}{}",
                            relation.path,
                            copy::COUPLING_COMPANION_MID,
                            relation.companion,
                            copy::COUPLING_COMMIT_TAIL
                        ),
                        None,
                    )
                })
                .chain((!unobserved_paths.is_empty()).then(|| unobserved(unobserved_paths)))
                .collect()
        }
    }
}
