pub const RELEASE_TITLE: &str = "Release notes";
pub const RELEASE_CLOSE: &str = "Close";
pub const RELEASE_FROM: &str = "From tag";
pub const RELEASE_TO: &str = "To tag";
pub const RELEASE_BUILD: &str = "Build release notes";
pub const RELEASE_COPY: &str = "Copy Markdown";
pub const RELEASE_EXPORT: &str = "Export Markdown";
pub const RELEASE_EXPORT_FILENAME: &str = "gitvane-changelog.md";
pub const RELEASE_BREAKING: &str = "Breaking changes";
pub const RELEASE_EMPTY: &str = "There are no commits between these tags.";
pub const RELEASE_NO_TAGS: &str = "Two tags are needed to build release notes.";
pub const RELEASE_TAGS_UNAVAILABLE: &str =
    "Tags could not be listed, so release notes are unavailable.";
pub const RELEASE_TAG_GONE: &str = "That tag no longer exists in this repository.";
pub const RELEASE_SELECT_DIFFERENT: &str = "Choose two different tags.";
pub const RELEASE_UNAVAILABLE: &str =
    "Release notes are unavailable for this repository or tag pair.";
pub const RELEASE_COPIED: &str = "Release notes copied to the clipboard.";
pub const RELEASE_EXPORTED: &str = "Release notes exported.";
pub const RELEASE_EXPORT_FAILED: &str = "Could not export release notes";
pub const RELEASE_OPEN_KEY_FAILED: &str = "Could not open the ticket";
pub const JOB_EXPORTING_RELEASE: &str = "Exporting release notes";
pub const JOB_OPENING_TICKET: &str = "Opening ticket";
pub const JOB_BUILDING_RELEASE: &str = "Building release notes";
pub const RELEASE_FAILED: &str = "Could not build release notes";

pub fn release_group_title(kind: &str, scope: Option<&str>) -> String {
    match scope {
        Some(scope) => format!("{kind} ({scope})"),
        None => kind.to_owned(),
    }
}
