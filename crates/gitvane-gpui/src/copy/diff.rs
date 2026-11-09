pub const JOB_LOADING_DIFF: &str = "Loading diff";
pub const JOB_LOADING_IMAGE: &str = "Loading image";
pub const DIFF_LOAD_FAILED: &str = "Could not load the diff";
pub const IMAGE_LOAD_FAILED: &str = "Could not load the image";
pub const DIFF_IDLE: &str = "Select a commit to see its changes";
pub const DIFF_FAILED: &str = "The diff could not be loaded";
pub const DIFF_PARENTS_UNKNOWN: &str = "Commit parents are unknown";
pub const DIFF_LOADING: &str = "Loading diff…";
pub const DIFF_NO_CHANGES: &str = "This commit has no file changes";
pub const DIFF_LAYOUT_UNIFIED: &str = "Unified";
pub const DIFF_LAYOUT_SPLIT: &str = "Split";
pub const DIFF_BINARY: &str = "Binary file not shown";
pub const IMAGE_BEFORE: &str = "Before";
pub const IMAGE_AFTER: &str = "After";
pub const IMAGE_LOADING: &str = "Loading image…";
pub const IMAGE_TOO_LARGE: &str = "Image too large to preview";
pub const IMAGE_UNSUPPORTED: &str = "Preview not supported";
pub const IMAGE_UNAVAILABLE: &str = "Image unavailable";
pub const IMAGE_ABSENT: &str = "No image";
pub const STATUS_ADDED: &str = "Added";
pub const STATUS_MODIFIED: &str = "Modified";
pub const STATUS_DELETED: &str = "Deleted";
pub const STATUS_RENAMED: &str = "Renamed";
pub const STATUS_COPIED: &str = "Copied";
pub const RENAME_ARROW: &str = " → ";

pub fn diff_summary(short: &str, files: usize) -> String {
    format!("{short} · {files} files")
}
