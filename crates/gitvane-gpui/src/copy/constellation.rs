use shared_types::{ReviewAnalysisStage, ReviewRelationKind, ReviewRepositoryPhase};

pub const JOB_LOADING_CONSTELLATION: &str = "Analysing the review";

pub fn constellation_job_label(
    phase: ReviewRepositoryPhase,
    stage: Option<ReviewAnalysisStage>,
) -> &'static str {
    match (phase, stage) {
        (ReviewRepositoryPhase::Resolving, _) => "Analysing the review: resolving the pull request",
        (ReviewRepositoryPhase::PreparingRepository, _) => {
            "Analysing the review: preparing the repository"
        }
        (ReviewRepositoryPhase::Complete, _) => JOB_LOADING_CONSTELLATION,
        (_, Some(ReviewAnalysisStage::Grouping)) => "Analysing the review: ordering changes",
        (_, Some(ReviewAnalysisStage::BuildingStacks)) => "Analysing the review: building stacks",
        (_, Some(ReviewAnalysisStage::Saving)) => "Analysing the review: saving stacks",
        (_, Some(ReviewAnalysisStage::ProcessingFiles) | None) => {
            "Analysing the review: reading changed files"
        }
    }
}
pub const CONSTELLATION_LOAD_FAILED: &str = "Could not load the review analysis";
pub const REVIEW_MODE_FILES: &str = "Files";
pub const REVIEW_MODE_CONSTELLATION: &str = "Constellation";
pub const CONSTELLATION_FIT: &str = "Fit to content";
pub const CONSTELLATION_FIT_WIDTH: &str = "Fit";
pub const CONSTELLATION_FIT_WIDTH_HINT: &str = "Fit the open stack to the canvas width";
pub const CONSTELLATION_PREVIOUS: &str = "Previous node";
pub const CONSTELLATION_NEXT: &str = "Next node";
pub const CONSTELLATION_LOADING: &str = "Loading the review analysis";
pub const CONSTELLATION_ABSENT: &str = "No review analysis is available for this pull request";
pub const CONSTELLATION_FAILED: &str = "The review analysis could not be prepared";
pub const CONSTELLATION_ANALYSE: &str = "Analyse";
pub const CONSTELLATION_UNLINKED: &str =
    "No local repository is linked to this pull request's repository";
pub const CONSTELLATION_UNLINKED_DETAIL: &str =
    "Open the repository once so it can be linked, then analyse again";
pub const CONSTELLATION_OPEN_REPOSITORY: &str = "Open repository";
pub const CONSTELLATION_RETRY: &str = "Try again";
pub const CONSTELLATION_FAILED_DETAIL: &str = "Refresh the review to try again";

pub const CONSTELLATION_REVIEWED_EXPAND: &str = "\u{25b8} Expand";
pub const CONSTELLATION_FOLD_OPEN: &str = "\u{25be} Collapse";

pub fn constellation_fold_closed(total: usize) -> String {
    format!("\u{25b8} Show all {total} hunks")
}

pub fn constellation_stack_caption(hunks: usize) -> String {
    format!("{} in this stack", super::plural(hunks, "hunk", "hunks"))
}

pub const CONSTELLATION_HUNK_COLLAPSE: &str = "\u{25b4} Show fewer lines";

pub fn constellation_more_lines(count: usize) -> String {
    format!("\u{25be} Show {} more", super::plural(count, "line", "lines"))
}

pub fn relation_label(kind: ReviewRelationKind) -> &'static str {
    match kind {
        ReviewRelationKind::SymbolDefUse => "uses",
        ReviewRelationKind::ModuleImport => "imports",
        ReviewRelationKind::TestSubject => "tests",
        ReviewRelationKind::GeneratedFrom => "generated",
        ReviewRelationKind::ConfigConsumer => "configures",
        ReviewRelationKind::SiblingPath => "sibling",
    }
}

pub fn relation_fanout(kind: ReviewRelationKind, count: usize) -> String {
    if count > 1 {
        format!("{} \u{d7}{count}", relation_label(kind))
    } else {
        relation_label(kind).to_owned()
    }
}

pub fn constellation_status(reviewed: usize, total: usize, stacks: usize) -> String {
    format!("{reviewed} of {total} reviewed \u{b7} {stacks} stacks")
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

pub fn constellation_linked(hunks: usize) -> String {
    format!("{hunks} linked hunks")
}
pub const CONSTELLATION_NOTE_PENDING: &str = "Pending";
