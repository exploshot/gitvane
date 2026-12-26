pub const JOB_LOADING_REVIEW: &str = "Loading pull request review";
pub const REVIEW_TAB_MISSING: &str = "The review tab is no longer available.";
pub const JOB_LOADING_REVIEW_STATUS: &str = "Loading pull request checks";
pub const REVIEW_MARK_LABEL: &str = "Reviewed";
pub const REVIEW_MARK_UNAVAILABLE: &str = "Review marks have not loaded yet";
pub const JOB_SAVING_REVIEW_MARK: &str = "Saving review mark";
pub const REVIEW_MARK_FAILED: &str = "Could not save the review mark";
pub const JOB_LOADING_REVIEW_HOTSPOTS: &str = "Loading file hotspots";
pub const REVIEW_HOTSPOTS_LOAD_FAILED: &str = "Could not load file hotspots";
pub const REVIEW_MARKS_LOAD_FAILED: &str = "Could not load review marks";

pub fn review_hotspot_badge(commit_count: u32) -> String {
    super::plural(commit_count, "commit", "commits")
}

pub fn review_file_unresolved(count: usize) -> String {
    format!("{count} open")
}

pub fn review_folder_progress(reviewed: usize, total: usize) -> String {
    format!("{reviewed}/{total}")
}

pub fn review_tree_progress(loaded: usize, total: Option<u64>) -> String {
    match total.filter(|total| *total >= loaded as u64) {
        Some(total) => format!("{loaded} of {total}"),
        None => loaded.to_string(),
    }
}

pub const JOB_LOADING_REVIEW_FILES: &str = "Loading remaining changed files";
pub const JOB_LOADING_REVIEW_DIFF: &str = "Loading file diff";
pub const REVIEW_ACTION_UNHANDLED: &str = "This action is not available in the review sidebar";
pub const REVIEW_FILES_FAILED: &str = "Could not load every changed file";
pub const REVIEW_LIST_SYNC_FAILED: &str = "Could not check pull requests for updates";
pub fn review_list_item_name(number: u64) -> String {
    format!("#{number}")
}
pub fn review_sync_notices_missed(count: u64) -> String {
    format!(
        "{} missed",
        super::plural(count, "pull request sync notice was", "pull request sync notices were")
    )
}
pub const REVIEW_SYNC_FAULT: &str = "Pull request cache maintenance failed";
pub const REVIEW_DIAGNOSTICS: &str = "The provider reported problems loading the review";
pub const REVIEW_CHECKS_LOAD_FAILED: &str = "Could not load all checks for the pull request";
pub const REVIEW_STATUS_HEAD_MOVED: &str =
    "The pull request changed while its checks were loading. Reload the review to see them.";
pub const REVIEW_FILES_HEAD_MOVED: &str =
    "The pull request changed while its files were loading. Reload the review to see them.";
pub const REVIEW_HEAD_MOVED_RELOADING: &str =
    "The pull request changed while its files were loading. The new version is being loaded.";
pub const REVIEW_LOAD_FAILED: &str = "Could not load the pull request review";
pub const REVIEW_COMMENTS_FAILED: &str = "Could not load the pull request comments";
pub const REVIEW_DIFF_FAILED: &str = "Could not show the file diff";
pub const REVIEW_REPOSITORY_UNRESOLVED: &str =
    "The provider repository of this pull request could not be resolved";
pub const REVIEW_PULL_REQUEST_UNAVAILABLE: &str = "The pull request is not loaded yet";
pub const REVIEW_RUNTIME_UNAVAILABLE: &str = "The review runtime is not available";
pub const REVIEW_OPEN_FAILED: &str = "Could not open the pull request in the browser";
pub const REVIEW_UNAVAILABLE: &str = "The pull request review is not available";
pub const REVIEW_REFRESH: &str = "Refresh";
pub const REVIEW_COPY_OID: &str = "Copy head commit";
pub const REVIEW_FORK: &str = "Fork";
pub const REVIEW_COPY_LINK: &str = "Copy link";
pub const REVIEW_DRAFTS_HINT: &str = "Unsent comments are posted with your review";
pub const REVIEW_MORE: &str = "More actions";
pub const REVIEW_BUTTON: &str = "Review";
pub const REVIEW_LOADING: &str = "Loading review";
pub const REVIEW_SIDE_OVERVIEW: &str = "Overview";
pub const REVIEW_TAB_FILES: &str = "Files";
pub const REVIEW_FILES_EMPTY: &str = "This pull request changes no files";
pub const REVIEW_SELECT_FILE: &str = "Select a file to see its changes";
pub const REVIEW_PATCH_UNAVAILABLE: &str = "The provider did not return a patch for this file";
pub const REVIEW_PATCH_TOO_LARGE: &str = "This change is too large: the provider sends no patch";
pub const REVIEW_PATCH_COLLAPSED: &str = "The provider collapsed this file and sent no patch";
pub const REVIEW_PATCH_BINARY: &str = "This is a binary file: there is no text patch";
pub const REVIEW_PATCH_NO_TEXT: &str =
    "No text patch: the provider counts no changed lines (binary, empty or too large)";
pub const REVIEW_PATCH_OVER_LIMIT: &str =
    "This diff is larger than GitVane reads, so no patch is shown";
pub const REVIEW_WAITING: &str = "Your review is waiting in the outbox";
pub const REVIEW_SEND_AGAIN: &str = "Send again";
pub const REVIEW_TAKE_BACK: &str = "Take back into the form";
pub const REVIEW_MAY_HAVE_ARRIVED: &str = "The review may already have reached the provider. Check the pull request before you submit it again.";
pub const REVIEW_ALREADY_SENT: &str = "The review has already been sent";
pub const REVIEW_OLDER_HEAD: &str =
    "This text was written for an earlier commit of this pull request";
pub const REVIEW_PATH_CHANGE_SEPARATOR: &str = " \u{2192} ";
pub const REVIEW_NOTICE_SEPARATOR: &str = "  ";
pub const REVIEW_MODE_LABEL: &str = "mode ";
pub const REVIEW_PREVIOUS_FILE: &str = "Previous file";
pub const REVIEW_NEXT_FILE: &str = "Next file";
pub const REVIEW_STATE_OPEN: &str = "Open";
pub const REVIEW_STATE_CLOSED: &str = "Closed";
pub const REVIEW_STATE_MERGED: &str = "Merged";
pub const REVIEW_STATE_LOCKED: &str = "Locked";
pub const REVIEW_FILE_INDEX_INVALID: &str = "The file position is out of range";
pub const REVIEW_FILE_COUNT_INVALID: &str = "A file count from the provider is out of range";
pub const REVIEW_COUNT_INVALID: &str = "A line count from the provider is out of range";
pub const REVIEW_THREAD_ANCHOR_REFUSED: &str =
    "A review thread was moved to its file's outdated comments";
pub const REVIEW_THREAD_HUNK_REFUSED: &str = "A review thread was loaded without its code context";
pub const REVIEW_THREAD_ORIGINAL_REFUSED: &str =
    "A review thread was loaded without its original lines";
pub const REVIEW_THREAD_LINE_INVALID: &str = "A comment line from the provider is out of range";

pub fn review_heading(number: u64, title: &str) -> String {
    format!("#{number} {title}")
}

pub fn review_footer_label(full_path: &str, number: u64) -> String {
    format!("{full_path} \u{b7} #{number}")
}

pub fn review_comments_capped(unread: usize) -> String {
    format!("The comments of {unread} older reviews are not shown. See them on the provider's page")
}

pub fn review_files_capped(missing: Option<u64>, limit: usize) -> String {
    match missing {
        Some(missing) => {
            format!(
                "{} because at most {limit} files are loaded.",
                super::plural(missing, "changed file is not shown", "changed files are not shown")
            )
        }
        None => {
            format!("Some changed files are not shown because at most {limit} files are loaded.")
        }
    }
}

pub const REVIEW_FILE_LOCAL: &str = "Local comparison";

pub fn review_local_comments_refused(paths: &[&str]) -> String {
    format!(
        "The provider refused the comments. It may not accept comments on files that only the \
         local comparison lists: {}",
        paths.join(", ")
    )
}

pub const JOB_SUBMITTING_REVIEW: &str = "Submitting pull request review";
pub const REVIEW_SUBMIT_FAILED: &str = "Could not submit the review";
pub const REVIEW_SUBMIT_UNCONFIRMED: &str = "The provider did not confirm the review";
pub const REVIEW_VERDICT_COMMENT: &str = "Comment";
pub const REVIEW_VERDICT_APPROVE: &str = "Approve";
pub const REVIEW_VERDICT_REQUEST_CHANGES: &str = "Request changes";
pub const REVIEW_DIALOG_COMMENT: &str = "Comment on the pull request";
pub const REVIEW_DIALOG_APPROVE: &str = "Approve the pull request";
pub const REVIEW_DIALOG_REQUEST_CHANGES: &str = "Request changes to the pull request";
pub const REVIEW_VERDICT_NOT_OPEN: &str = "Only open pull requests can be reviewed";
pub const REVIEW_VERDICT_NOT_OFFERED: &str =
    "The provider does not offer this review action for this pull request";
pub const REVIEW_APPROVAL_BODY_UNSUPPORTED: &str =
    "This provider approves without a message; clear the text to approve";
pub const REVIEW_VERDICT_REQUIRED: &str = "Choose a verdict before submitting the review";
pub const REVIEW_VERDICT_LOADING: &str = "Wait for the pull request to finish loading";
pub const REVIEW_SUBMIT_CONFIRM: &str = "Submit";
pub const REVIEW_BODY_PLACEHOLDER: &str = "Write the review summary";
pub const REVIEW_COMMENT_BODY_REQUIRED: &str = "Write a comment before submitting";
pub const REVIEW_BODY_TOO_LONG: &str = "The review summary is too long";

pub const REVIEW_PREVIEW: &str = "Preview";
pub const REVIEW_COMMENT_NOW: &str = "Comment now";
pub const REVIEW_CONVERSATION_COMMENT: &str = "Comment on the pull request";
pub const REVIEW_PREVIEW_UNLINKED: &str = "Link a local repository to preview this pull request";
pub const REVIEW_PREVIEW_REPOSITORY_CLOSED: &str =
    "Open the linked repository to preview this pull request";
pub const REVIEW_PREVIEW_TARGET_MISSING: &str =
    "The repository pull request list does not include this pull request yet";
pub const REVIEW_PREVIEW_PROBING: &str = "Checking the preview runtime";
pub const REVIEW_PREVIEW_RUNTIME_INSTALLING: &str = "Installing the preview runtime";
pub const REVIEW_PREVIEW_INSTALL: &str = "Install preview runtime";
pub const REVIEW_PREVIEW_CARD_PURPOSE: &str =
    "Previews run this pull request in a disposable virtual machine.";
pub const REVIEW_PREVIEW_CARD_MISSING_LABEL: &str = "Missing";
pub const REVIEW_PREVIEW_CARD_MISSING: &str = "Guest runtime (base guest image)";
pub const REVIEW_PREVIEW_INSTALL_SUBJECT: &str =
    "Download the base guest image from its pinned OCI artifact";
pub const REVIEW_PREVIEW_INSTALL_WARNING: &str =
    "The image is verified against its pinned digest and installed in the application data folder.";
pub const REVIEW_PREVIEW_PROBE_FAILED: &str = "Could not check the preview runtime";
pub const REVIEW_PREVIEW_INSTALL_FAILED: &str = "Could not install the preview runtime";
pub const REVIEW_PREVIEW_TAB_FAILED: &str = "Could not find the linked repository tab";
pub const REVIEW_PATCH_DOWNLOAD: &str = "Download patch";
pub const REVIEW_PATCH_UNLINKED: &str = "Link a local repository to download patches";
pub const REVIEW_IMAGE_UNLINKED: &str = "Link a local repository to preview changed images";
pub const REVIEW_LOCAL_DIFF_MISSING: &str =
    "The linked repository has no local diff for this file; showing the provider diff";
pub const REVIEW_PATCH_NO_FILE: &str = "Select a file to download its patch";
pub const REVIEW_PATCH_FALLBACK_NAME: &str = "file.patch";
pub const REVIEW_PATCH_SUFFIX: &str = ".patch";
pub const JOB_EXPORTING_PATCH: &str = "Saving patch";
pub const REVIEW_PATCH_EXPORT_FAILED: &str = "Could not save the patch";
pub const REVIEW_CREDENTIAL_PENDING: &str = "Waiting for keychain";
pub const REVIEW_REFERENCED_ISSUE: &str = "Referenced by this pull request";
pub const REVIEW_ISSUES_LOAD_FAILED: &str = "Could not load linked issues";
pub const REVIEW_ISSUES_NOT_LINKED: &str = "Link a local repository to list its issues";
pub const REVIEW_ISSUE_OPTIONS_LOAD_FAILED: &str = "Could not load issues to link";
pub const REVIEW_ISSUE_SAVE_FAILED: &str = "Could not save the issue link";
pub const JOB_LOADING_REVIEW_ISSUES: &str = "Loading linked issues";
pub const JOB_LOADING_REVIEW_ISSUE_OPTIONS: &str = "Loading issues to link";
pub const JOB_SAVING_REVIEW_ISSUE: &str = "Saving the issue link";
pub const REVIEW_LINK_REPOSITORY: &str = "Link local repository";
pub const REVIEW_REANALYZE: &str = "Reanalyze";
pub const REVIEW_DRAFTS_SAVED: &str = "Saved";

pub const REVIEW_SYNC_RATE_LIMITED: &str =
    "The provider is rate limiting requests; review sync resumes automatically";
pub const REVIEW_SYNC_OFFLINE: &str = "The provider is unreachable; showing cached pull requests";
pub const REVIEW_SYNC_SAAS_DOWN: &str = "The GitVane service is unreachable; team sync is paused";
pub const REVIEW_SYNC_SAAS_REFUSED: &str =
    "The GitVane service refused this device; sign in again to resume team sync";
