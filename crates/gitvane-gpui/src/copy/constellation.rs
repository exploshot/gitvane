use super::{FIT_CONFIRMED, FIT_SAID_BY_AGENT, JOB_LOADING_CONSTELLATION};

use review_analysis::FitGap;
use shared_types::{ReviewAnalysisStage, ReviewRelationKind, ReviewRepositoryPhase};

pub fn constellation_job_label(
    phase: ReviewRepositoryPhase,
    stage: Option<ReviewAnalysisStage>,
) -> &'static str {
    match (phase, stage) {
        (ReviewRepositoryPhase::Resolving, _) => super::CONSTELLATION_ANALYSING_RESOLVING.as_str(),
        (ReviewRepositoryPhase::PreparingRepository, _) => {
            super::CONSTELLATION_ANALYSING_PREPARING.as_str()
        }
        (ReviewRepositoryPhase::Complete, _) => JOB_LOADING_CONSTELLATION.as_str(),
        (_, Some(ReviewAnalysisStage::Grouping)) => {
            super::CONSTELLATION_ANALYSING_ORDERING.as_str()
        }
        (_, Some(ReviewAnalysisStage::BuildingStacks)) => {
            super::CONSTELLATION_ANALYSING_BUILDING.as_str()
        }
        (_, Some(ReviewAnalysisStage::Saving)) => super::CONSTELLATION_ANALYSING_SAVING.as_str(),
        (_, Some(ReviewAnalysisStage::ProcessingFiles) | None) => {
            super::CONSTELLATION_ANALYSING_READING.as_str()
        }
    }
}

pub fn constellation_fold_closed(total: usize) -> String {
    super::constellation_show_hunks(total)
}

pub fn constellation_stack_caption(hunks: usize) -> String {
    super::constellation_stack_hunks(hunks)
}

pub fn constellation_more_lines(count: usize) -> String {
    super::constellation_show_lines(count)
}

pub fn relation_label(kind: ReviewRelationKind) -> &'static str {
    match kind {
        ReviewRelationKind::SymbolDefUse => super::RELATION_USES.as_str(),
        ReviewRelationKind::ModuleImport => super::RELATION_IMPORTS.as_str(),
        ReviewRelationKind::TestSubject => super::RELATION_TESTS.as_str(),
        ReviewRelationKind::GeneratedFrom => super::RELATION_GENERATED.as_str(),
        ReviewRelationKind::ConfigConsumer => super::RELATION_CONFIGURES.as_str(),
        ReviewRelationKind::SiblingPath => super::RELATION_SIBLING.as_str(),
    }
}

pub fn relation_fanout(kind: ReviewRelationKind, count: usize) -> String {
    if count > 1 {
        format!("{} \u{d7}{count}", relation_label(kind))
    } else {
        relation_label(kind).to_owned()
    }
}

pub fn numbered_step_title(step: usize, title: &str) -> String {
    format!("{step}. {title}")
}

pub fn constellation_location(path: &str, lines: Option<(u32, u32)>) -> String {
    match lines {
        Some((start, end)) => format!("{path}:{start}\u{2013}{end}"),
        None => path.to_owned(),
    }
}

pub fn constellation_changes(additions: u32, deletions: u32) -> String {
    format!("+{additions} \u{2212}{deletions}")
}
pub fn fit_step(title: &str, parts: usize) -> String {
    format!("{title} \u{b7} {}", super::fit_part_count(parts))
}
pub fn fit_link(
    incoming: bool,
    step: usize,
    title: &str,
    kind: ReviewRelationKind,
    via: Option<&str>,
) -> String {
    let relation = relation_label(kind);
    let relation = match via {
        Some(via) => format!("{relation} {via}"),
        None => relation.to_owned(),
    };
    let step = numbered_step_title(step, title);
    if incoming { super::fit_link_from(step, relation) } else { super::fit_link_to(step, relation) }
}
pub fn fit_gap(gap: FitGap) -> &'static str {
    match gap {
        FitGap::Unconnected => super::FIT_GAP_UNCONNECTED.as_str(),
        FitGap::Unused => super::FIT_GAP_UNUSED.as_str(),
        FitGap::Untested => super::FIT_GAP_UNTESTED.as_str(),
    }
}
pub fn fit_suggestion(confirmed: bool, from: &str, to: &str, agreement: &str) -> String {
    let source = if confirmed { FIT_CONFIRMED } else { FIT_SAID_BY_AGENT };
    format!("{from} \u{2194} {to} \u{b7} {agreement} \u{b7} {source}")
}
pub fn fit_dropped(count: u32) -> String {
    super::fit_dropped_count(count)
}
