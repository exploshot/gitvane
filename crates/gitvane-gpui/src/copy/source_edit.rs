pub const SOURCE_EDIT: &str = "Edit file";
pub const SOURCE_READ_ONLY: &str = "Read-only";
pub const SOURCE_LABEL: &str = "File contents";
pub const SOURCE_SAVE: &str = "Save file";
pub const SOURCE_CANCEL: &str = "Cancel editing";
pub const SOURCE_DIRTY: &str = "Unsaved changes";
pub const SOURCE_SAVING: &str = "Saving…";
pub const SOURCE_RELOAD: &str = "Discard my edits and reload";
pub const SOURCE_PLACEHOLDER: &str = "Empty file";
pub const JOB_OPENING_FILE: &str = "Opening file";
pub const JOB_SAVING_FILE: &str = "Saving file";
pub const SOURCE_OPEN_FAILED: &str = "Could not open the file";
pub const SOURCE_SAVE_FAILED: &str = "Could not save the file; your text is kept";
pub const SOURCE_UNAVAILABLE: &str = "This file cannot be edited";
pub const SOURCE_MISSING: &str = "This file is no longer present in the working tree.";
pub const SOURCE_NOT_REGULAR: &str = "Only regular files without symlink ancestors can be edited.";
pub const SOURCE_BINARY: &str = "Binary files cannot be edited here.";
pub const SOURCE_NOT_UTF8: &str = "Only valid UTF-8 text can be edited here.";
pub const SOURCE_UNSAVED_EDIT: &str = "Save or cancel your edit before changing the selection";
pub const SOURCE_UNSUPPORTED_PLATFORM: &str = "File editing is unavailable on this platform.";

const BYTES_PER_MIB: usize = 1024 * 1024;

pub fn source_too_large() -> String {
    format!(
        "Files larger than {} MiB cannot be edited here.",
        git_engine::MAX_EDIT_BYTES / BYTES_PER_MIB
    )
}

pub fn source_label(path: &str) -> String {
    format!("{SOURCE_LABEL} — {path}")
}
