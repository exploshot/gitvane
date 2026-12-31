use review_analysis::FitGap;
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
pub const REVIEW_MODE_FIT: &str = "How it fits together";
pub const FIT_FOUND_IN_CODE: &str = "found in the code";
pub const FIT_THIS_SIDE: &str = "This side";
pub const CONSTELLATION_FIT: &str = "Fit to content";
pub const CANVAS_ZOOM_RESET: &str = "Reset zoom to 100%";
pub const CONSTELLATION_FIT_WIDTH: &str = "Fit";
pub const CONSTELLATION_FIT_WIDTH_HINT: &str = "Fit the open stack to the canvas width";
pub const CONSTELLATION_PREVIOUS: &str = "Previous node";
pub const CONSTELLATION_NEXT: &str = "Next node";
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
    format!("\u{25b8} Show all {}", super::plural(total, "hunk", "hunks"))
}

pub fn constellation_stack_caption(hunks: usize) -> String {
    format!("{} in this stack", super::plural(hunks, "hunk", "hunks"))
}

pub const CONSTELLATION_OPEN_DIFF: &str = "Open the full file diff";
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
    super::plural(hunks, "linked hunk", "linked hunks")
}
pub const CONSTELLATION_NOTE_PENDING: &str = "Pending";

pub fn fit_step(title: &str, parts: usize) -> String {
    format!("{title} \u{b7} {}", super::plural(parts, "part", "parts"))
}

pub fn fit_link(
    incoming: bool,
    step: usize,
    title: &str,
    kind: ReviewRelationKind,
    via: Option<&str>,
) -> String {
    let direction = if incoming { "from" } else { "to" };
    let relation = relation_label(kind);
    let via = via.map(|via| format!(" {via}")).into_iter().collect::<String>();
    format!("{direction} {} \u{b7} {relation}{via}", numbered_step_title(step, title))
}

pub fn fit_more(count: usize) -> String {
    super::plural(count, "more connection", "more connections")
}

pub fn fit_gap(gap: FitGap) -> &'static str {
    match gap {
        FitGap::Unconnected => "Nothing found that connects this part",
        FitGap::Unused => "Nothing found that uses this part",
        FitGap::Untested => "Nothing found that tests this part",
    }
}

pub const FIT_LOADING: &str = "Reading how the changes fit together";
pub const FIT_NO_CHANGES: &str = "No changes to show";
pub const FIT_CLOSE: &str = "Close";
pub const FIT_FAILED: &str = "Could not show how the changes fit together";
pub const FIT_WORKING_FOLDER: &str = "Working folder";
pub const FIT_SAVE_FAILED: &str = "The suggestions could not be kept";
pub const FIT_ASK: &str = "Ask the AI help";
pub const FIT_ASKING: &str = "Asking the AI help what else belongs together";
pub const FIT_ASK_FAILED: &str = "Could not get suggestions";
pub const FIT_CONFIRM: &str = "Confirm";
pub const FIT_REMOVE: &str = "Remove";
pub const FIT_OPEN_FIRST: &str = "Open first place";
pub const FIT_OPEN_SECOND: &str = "Open second place";
pub const FIT_SAID_BY_AGENT: &str = "said by the agent";
pub const FIT_CONFIRMED: &str = "said by the agent, confirmed by you";
pub const FIT_NONE_SUGGESTED: &str = "No suggestion held";

pub fn fit_suggestion(confirmed: bool, from: &str, to: &str, agreement: &str) -> String {
    let source = if confirmed { FIT_CONFIRMED } else { FIT_SAID_BY_AGENT };
    format!("{from} \u{2194} {to} \u{b7} {agreement} \u{b7} {source}")
}

pub fn fit_dropped(count: usize) -> String {
    let suggestions = super::plural(count, "suggestion", "suggestions");
    format!("{suggestions} not shown: place or text not found")
}
