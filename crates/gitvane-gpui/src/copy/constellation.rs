use shared_types::ReviewRelationKind;

pub const JOB_LOADING_CONSTELLATION: &str = "Loading review constellation";
pub const CONSTELLATION_LOAD_FAILED: &str = "Could not load the review analysis";
pub const REVIEW_MODE_FILES: &str = "Files";
pub const REVIEW_MODE_CONSTELLATION: &str = "Constellation";
pub const CONSTELLATION_FIT: &str = "Fit to content";
pub const CONSTELLATION_PREVIOUS: &str = "Previous node";
pub const CONSTELLATION_NEXT: &str = "Next node";
pub const CONSTELLATION_LOADING: &str = "Loading the review analysis";
pub const CONSTELLATION_ABSENT: &str = "No review analysis is available for this pull request";
pub const CONSTELLATION_FAILED: &str = "The review analysis could not be loaded";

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

pub fn constellation_status(reviewed: usize, total: usize, stacks: usize) -> String {
    format!("{reviewed} of {total} reviewed \u{b7} {stacks} stacks")
}

pub fn constellation_counts(sections: usize, hunks: usize) -> String {
    format!("{sections} sections \u{b7} {hunks} hunks")
}
