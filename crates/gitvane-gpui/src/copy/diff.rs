use shared_types::settings_schema::group_digits;

pub const JOB_LOADING_DIFF: &str = "Loading diff";
pub const JOB_LOADING_IMAGE: &str = "Loading image";
pub const DIFF_LOAD_FAILED: &str = "Could not load the diff";
pub const FETCH_MISSING_FILES: &str = "Fetch missing files";
pub const JOB_FETCHING_MISSING_FILES: &str = "Fetching missing files";
pub const FETCH_MISSING_FAILED: &str = "Could not fetch the missing files";
pub const FETCH_MISSING_CANCEL_FAILED: &str = "Could not cancel fetching the missing files";
pub const IMAGE_LOAD_FAILED: &str = "Could not load the image";
pub const JOB_LOADING_TABLE: &str = "Loading table";
pub const TABLE_LOAD_FAILED: &str = "Could not load the table";
pub const DIFF_VIEW_TABLE: &str = "Table";
pub const DIFF_VIEW_TEXT: &str = "Text";
pub const TABLE_REFUSED: &str = "the file is too large, has too many rows or columns or too long a cell, \
                                 or is not a complete table";
pub const TABLE_LOADING: &str = "Loading\u{2026}";
pub const TABLE_BY_POSITION: &str = "Rows by position";
pub const TABLE_DESCRIPTION_CHANGED: &str = "description changed";
pub const SYNTAX_UNRESOLVED_LANGUAGE: &str = "No syntax grammar for this language";
pub const SYNTAX_THEME_UNBUILDABLE: &str = "Could not build the editor syntax theme";
pub const SYNTAX_THEME_SUBJECT: &str = "editor";
pub const SYNTAX_OVERSIZE: &str = "File too large to syntax highlight";
pub const DIFF_IDLE: &str = "Select a commit to see its changes";
pub const DIFF_TOO_LARGE: &str = "This diff is too large to display";
pub const DIFF_NO_CHANGES: &str = "No file changes to show";
pub const DIFF_LAYOUT_UNIFIED: &str = "Inline";
pub const DIFF_LAYOUT_SPLIT: &str = "Split";
pub const DIFF_MODE_FILE: &str = "File";
pub const DIFF_WRAP: &str = "Wrap";
pub const DIFF_MORE: &str = "More diff actions";
pub const DIFF_HINT_LINE_BREAK: &str = "\n";
pub const DIFF_IGNORE_WHITESPACE: &str = "Ignore whitespace";
pub const JOB_LOADING_FILE_VIEW: &str = "Loading file";
pub const FILE_VIEW_UNAVAILABLE: &str = "No text preview for this file in this revision";
pub const FILE_VIEW_FAILED: &str = "Could not load the file";
pub const DIFF_EDIT_IN_WORKING_DIRECTORY: &str = "Edit in Working Directory";
pub const DIFF_RENAMED_FROM: &str = "renamed from";
pub const HUNK_STAGE: &str = "Stage hunk";
pub const HUNK_UNSTAGE: &str = "Unstage hunk";
pub const HUNK_DISCARD: &str = "Discard hunk";
pub const FILE_REVERT: &str = "Revert file";
pub const FILE_REVERT_NOT_DOWNLOADED: &str =
    "Download the old version from Git LFS before reverting this file";
pub const FILE_REVERT_TOO_LARGE: &str = "This file is too large to revert";
pub const HUNK_REVERT: &str = "Revert hunk";
pub const DIFF_FOCUS: &str = "Expand diff";
pub const DIFF_CLOSE: &str = "Close diff";
pub const HUNK_PREVIOUS: &str = "Previous change";
pub const HUNK_NEXT: &str = "Next change";
pub const ENCODING_UTF8: &str = "UTF-8";
pub const ENCODING_UTF8_BOM: &str = "UTF-8 BOM";
pub const ENCODING_UTF16_LE: &str = "UTF-16 LE";
pub const ENCODING_UTF16_BE: &str = "UTF-16 BE";
pub const ENCODING_UNKNOWN: &str = "Unknown encoding";

pub fn diff_change_position(position: usize, total: usize) -> String {
    format!("Change {position} of {total}")
}
pub const PANE_LAYOUT_LOAD_FAILED: &str = "Could not restore the saved diff pane layout";
pub const PANE_LAYOUT_SAVE_FAILED: &str = "Could not save the diff pane layout";
pub const DIFF_RESTORE: &str = "Restore graph";
pub const DIFF_BINARY: &str = "Binary file not shown";
pub const DIFF_CONTENT_UNCHANGED: &str = "Content unchanged";
pub const DIFF_AGENT_MARKER_LABEL: &str = "Agent suggestion on this line";
pub const IMAGE_BEFORE: &str = "Before";
pub const IMAGE_AFTER: &str = "After";
pub const IMAGE_TOO_LARGE: &str = "Image too large to preview";
pub const IMAGE_UNSUPPORTED: &str = "Preview not supported";
pub const IMAGE_LFS_NOT_DOWNLOADED: &str =
    "This file is stored with Git LFS and has not been downloaded yet";
pub const IMAGE_LFS_DAMAGED: &str = "This Git LFS object is damaged";
pub const LFS_DOWNLOADING: &str = "Downloading";
pub const LFS_DOWNLOAD_JOB_LABEL: &str = "Download Git LFS file";
pub const LFS_UPLOAD_JOB_LABEL: &str = "Upload Git LFS files";
pub const LFS_DOWNLOAD_FAILED: &str = "Could not download the Git LFS file";

pub fn lfs_download_label(bytes: u64) -> String {
    format!("Download {}", image_bytes(bytes))
}

pub fn lfs_download_too_large_label(bytes: u64) -> String {
    format!("{} \u{2014} too large to show here", image_bytes(bytes))
}
pub const JOB_LOADING_SOUND: &str = "Loading sound";
pub const SOUND_LOAD_FAILED: &str = "Could not load the sound";
pub const SOUND_ABSENT: &str = "no file";
pub const SOUND_TOO_LARGE: &str = "Sound file too large to preview";
pub const SOUND_UNSUPPORTED: &str = "This sound format is not supported";
pub const SOUND_MALFORMED: &str = "Could not read this sound file";
pub const SOUND_TOO_LONG: &str = "Sound too long to preview";
pub const SOUND_TOO_MANY_CHANNELS: &str = "This sound has too many channels to preview";
pub const SOUND_DAMAGED: &str = "Part of this file could not be decoded";
pub const SOUND_PLAY: &str = "Play";
pub const SOUND_PAUSE: &str = "Pause";
pub const SOUND_DIFFERENCE: &str = "Difference";
pub const SOUND_DIFFERENCE_LEGEND: &str = "Red is louder after, blue is quieter after";
pub const SOUND_POSITION: &str = "Position in the sound";
pub const SOUND_NO_OUTPUT: &str = "There is no sound output device";
pub const SOUND_DEVICE_LOST: &str = "The sound output device stopped";

pub fn sound_playback_failed(detail: &str) -> String {
    format!("Could not play the sound: {detail}")
}

pub fn sound_side_notice(side: &str, notice: &str) -> String {
    format!("{side}: {notice}")
}

pub fn sound_facts(side: &str, seconds: f32, rate: u32, channels: usize) -> String {
    let plural = if channels == 1 { "channel" } else { "channels" };
    format!("{side}: {seconds:.2} s, {rate} Hz, {channels} {plural}")
}

pub fn sound_position(position: f32, length: f32) -> String {
    format!("{position:.1} / {length:.1} s")
}

pub const JOB_LOADING_UASSET: &str = "Loading Unreal asset";
pub const UASSET_LOAD_FAILED: &str = "Could not load the Unreal asset";
pub const UASSET_ABSENT: &str = "There is no preview for this file";
pub const UASSET_FILE_MISSING: &str = "This file is no longer in the working tree";
pub const UASSET_NOT_A_FILE: &str = "This path is not a regular file";
pub const UASSET_OBJECT_MISSING: &str =
    "The stored contents of this file are not in the repository";
pub const UASSET_UNREADABLE: &str = "This file cannot be read on this computer";
pub const UASSET_NOT_A_PACKAGE: &str = "Not an Unreal package";
pub const UASSET_UNVERSIONED: &str = "Unversioned package, not previewed";
pub const UASSET_COOKED: &str = "Cooked package, not previewed";
pub const UASSET_MALFORMED: &str = "Could not read this Unreal package";
pub const UASSET_TOO_LARGE: &str = "Unreal asset too large to preview";
pub const UASSET_NO_THUMBNAIL: &str = "No thumbnail in this asset";
pub const UASSET_CLASS: &str = "Class";
pub const UASSET_ENGINE_VERSION: &str = "Engine version";
pub const UASSET_DEPENDENCIES: &str = "Dependencies";
pub const UASSET_IMPORTS: &str = "Imports";
pub const UASSET_EXPORTS: &str = "Exports";
pub const UASSET_NOT_LISTED: &str = "not listed, the table is too large or unreadable";
pub const UASSET_CLASS_UNKNOWN: &str = "Unknown";
pub const DESCRIPTION_IMAGE_LIMIT: &str = "A description loads at most twelve images";

pub const DESCRIPTION_IMAGES_FAILED: &str = "Could not load images in this description";

pub const IMAGE_SWIPE_LABEL: &str = "Reveal after image";
pub const IMAGE_ABSENT: &str = "No image";
pub const STATUS_ADDED: &str = "Added";
pub const STATUS_MODIFIED: &str = "Modified";
pub const STATUS_DELETED: &str = "Deleted";
pub const STATUS_RENAMED: &str = "Renamed";
pub const STATUS_LETTER_ADDED: &str = "A";
pub const STATUS_LETTER_MODIFIED: &str = "M";
pub const STATUS_LETTER_DELETED: &str = "D";
pub const STATUS_LETTER_RENAMED: &str = "R";
pub const STATUS_COPIED: &str = "Copied";
pub const STATUS_LETTER_COPIED: &str = "C";
pub const STATUS_LETTER_UNTRACKED: &str = "U";

pub const DIFF_CONTEXT_ABOVE: &str = "Show context above";
pub const DIFF_CONTEXT_BELOW: &str = "Show context below";
pub const DIFF_CONTEXT_ALL_SHOWN: &str = "All context shown";
pub const DIFF_CONTEXT_LESS: &str = "Show less context";
pub const DIFF_SHOW_WHOLE_LINE: &str = "Show the whole line";
pub const HUNK_COLLAPSE: &str = "Collapse change";
pub const HUNK_EXPAND: &str = "Expand change";
pub const HUNK_COLLAPSE_ALL: &str = "Collapse all changes";
pub const HUNK_EXPAND_ALL: &str = "Expand all changes";
pub const DIFF_CONTEXT_INVALID: &str =
    "The context response does not match the requested source lines.";
pub const DIFF_CONTEXT_REFUSED: &str = "That context cannot be expanded or reduced here.";
pub const DIFF_CONTEXT_FAILED: &str = "Could not load context. Try again.";
pub const JOB_LOADING_CONTEXT: &str = "Loading context";
pub const JOB_LOADING_HIGHLIGHTING: &str = "Loading highlighting";
pub const HIGHLIGHT_SOURCE_FAILED: &str = "Highlighting could not read a file";

pub fn table_key(column: &str) -> String {
    format!("Rows by {column}")
}

pub fn table_changed_columns(count: usize) -> String {
    super::plural(count, "changed column", "changed columns")
}

pub fn table_moved_rows(count: usize) -> String {
    super::plural(count, "moved row", "moved rows")
}

pub fn diff_context_count(count: u32) -> String {
    super::plural(count, "unchanged line", "unchanged lines")
}
pub fn image_dimensions(width: u32, height: u32) -> String {
    format!("{width} \u{d7} {height} px")
}

pub fn image_bytes(bytes: u64) -> String {
    format!("{} B", group_digits(bytes))
}

pub const LFS_HEADER_NOT_DOWNLOADED: &str = ", not downloaded";
pub const LFS_HEADER_DAMAGED: &str = ", damaged";

pub fn stat_lfs_header(bytes: u64, state: &str) -> String {
    format!("Stored with Git LFS, {}{state}", image_bytes(bytes))
}

pub fn image_undrawn(count: usize) -> String {
    super::plural(count, "element not drawn", "elements not drawn")
}

fn signed(value: i64) -> String {
    let sign = if value >= 0 { '+' } else { '\u{2212}' };
    format!("{sign}{}", group_digits(value.unsigned_abs()))
}

pub fn image_size_change(bytes: i64) -> String {
    format!("Size \u{394} {} B", signed(bytes))
}

pub fn image_dimension_change(width: i64, height: i64) -> String {
    format!("Dimensions \u{394} {} \u{d7} {} px", signed(width), signed(height))
}

pub const LFS_FILE_COMMENTS_ONLY: &str =
    "LFS line numbers differ; add file comments at the provider.";

pub const LFS_CONSENT_TITLE: &str = "Load this file from another server?";
pub const LFS_CONSENT_CANCEL: &str = "Do not download";
pub const LFS_CONSENT_ACCEPT: &str = "Download once";
pub const LFS_CONSENT_BUSY: &str = "This download did not start: another one waits for your permission. Answer that question, then try again.";
pub const LFS_CONSENT_ONCE: &str = "This permission is for one download. Nothing is remembered. The file in your folder stays unchanged.";
pub const LFS_CHECKOUT_CONSENT_TITLE: &str = "Load Git LFS files from another server?";
pub const LFS_WORKSPACE_CONSENT_TITLE: &str = "Load large files for this remote workspace?";
pub const LFS_WORKSPACE_CONSENT_ACCEPT: &str = "Remember and download";
pub const LFS_WORKSPACE_CONSENT_REMEMBERED: &str = "GitVane remembers this address for this workspace and asks again when it changes. Forget it in repository settings, General.";
pub const LFS_WORKSPACE_CHANGED_TITLE: &str = "Load large files from a new address?";
pub const LFS_WORKSPACE_CHANGED_ONCE: &str = "For this download only; the remembered address stays. To use the new one, forget the old one in repository settings, General.";
pub const LFS_CHECKOUT_CONSENT_ONCE: &str = "This permission is for one download of the files below. Nothing is remembered. Files you have changed since then are not touched.";
pub const LFS_CHECKOUT_FAILED: &str = "Could not download the Git LFS files";
pub const LFS_LEFT_LIST_FAILED: &str = "Could not keep the list of Git LFS files";

pub fn lfs_more_files(count: usize) -> String {
    format!("and {count} more")
}

fn lfs_address_place(is_inside: bool) -> &'static str {
    if is_inside { " This address is inside a private network or on this computer." } else { "" }
}

pub fn lfs_workspace_changed_body(
    address: &str,
    remembered: &str,
    is_inside: bool,
    workspace: &str,
) -> String {
    let place = lfs_address_place(is_inside);
    format!(
        "The address for the large files of the remote workspace {workspace} has changed. Remembered: {remembered}. New: {address}.{place} This computer downloads the files at the new address without a sign-in and sends them to the remote computer."
    )
}

pub fn lfs_workspace_consent_body(address: &str, is_inside: bool, workspace: &str) -> String {
    let place = lfs_address_place(is_inside);
    format!(
        "The remote workspace {workspace} names this address for its large files: {address}.{place} This computer downloads the files there and sends them to the workspace: the remote computer receives the files of the repository at this address. Your sign-in for that address is sent only to it, never to the remote computer."
    )
}

pub fn lfs_checkout_consent_body(host: &str, storage: bool, repository: &str) -> String {
    if storage {
        format!(
            "The large files of {repository} are at {host}, inside a private network. GitVane will load them from there. No sign-in is sent to it. Until then the files stay pointers."
        )
    } else {
        format!(
            "The repository in {repository} names {host} for large files. GitVane will send that server the IDs and sizes of these files. No sign-in is sent, including any sign-in stored for that host. Until then the files stay pointers."
        )
    }
}

pub const LFS_PUSH_CONSENT_TITLE: &str = "Upload large files to another server?";
pub const LFS_PUSH_CONSENT_CANCEL: &str = "Do not push";
pub const LFS_PUSH_CONSENT_ACCEPT: &str = "Upload and push";
pub const LFS_PUSH_CONSENT_ONCE: &str =
    "This permission is for this one push. Nothing is remembered.";

pub fn lfs_push_consent_body(host: &str, storage: bool) -> String {
    if storage {
        format!(
            "The large files of this push go to {host}, inside a private network or another storage. No sign-in is sent to it."
        )
    } else {
        format!(
            "The repository names {host} for large files. GitVane will upload the large files of this push there. No sign-in is sent, including any sign-in stored for that host."
        )
    }
}

pub fn lfs_consent_body(host: &str, storage: bool) -> String {
    if storage {
        format!(
            "This large file is at {host}, inside a private network. GitVane will load it from there. No sign-in is sent to it."
        )
    } else {
        format!(
            "The repository names {host} for large files. GitVane will send that server the ID and size of this file. No sign-in is sent, including any sign-in stored for that host."
        )
    }
}

pub fn uasset_list_heading(label: &str, added: usize, removed: usize) -> String {
    format!("{label}: {added} added, {removed} removed")
}

pub fn uasset_list_unknown(label: &str) -> String {
    format!("{label}: {UASSET_NOT_LISTED}")
}

pub fn uasset_added_line(name: &str) -> String {
    format!("+ {name}")
}

pub fn uasset_removed_line(name: &str) -> String {
    format!("- {name}")
}

pub fn uasset_more_lines(count: usize) -> String {
    format!("{count} more not shown")
}

pub fn uasset_unsupported_version(legacy: i32, object: i32, object_ue5: i32) -> String {
    format!(
        "This Unreal version is not supported yet (file version {legacy}, UE4 {object}, UE5 \
         {object_ue5})"
    )
}
