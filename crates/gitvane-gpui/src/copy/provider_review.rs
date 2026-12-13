pub const JOB_LOADING_REVIEW: &str = "Loading pull request review";
pub const JOB_LOADING_REVIEW_STATUS: &str = "Loading pull request checks";
pub const REVIEW_MARK_LABEL: &str = "Reviewed";
pub const REVIEW_MARK_UNAVAILABLE: &str =
    "Marking needs the review analysis. Open the Constellation to run it.";
pub const JOB_SAVING_REVIEW_MARK: &str = "Saving review mark";
pub const REVIEW_MARK_FAILED: &str = "Could not save the review mark";
pub const JOB_LOADING_REVIEW_HOTSPOTS: &str = "Loading file hotspots";
pub const REVIEW_HOTSPOTS_LOAD_FAILED: &str = "Could not load file hotspots";
pub const REVIEW_MARKS_LOAD_FAILED: &str = "Could not load review marks";

pub fn review_hotspot_badge(commit_count: u32) -> String {
    format!("{commit_count} commits")
}

pub fn review_file_unresolved(count: usize) -> String {
    format!("{count} open")
}

pub fn review_folder_progress(reviewed: usize, total: usize) -> String {
    format!("{reviewed}/{total}")
}

pub fn review_tree_progress(loaded: usize, total: Option<u64>) -> String {
    match total {
        Some(total) => format!("{loaded} of {total}"),
        None => loaded.to_string(),
    }
}

pub const JOB_LOADING_REVIEW_FILES: &str = "Loading remaining changed files";
pub const JOB_LOADING_REVIEW_DIFF: &str = "Loading file diff";
pub const REVIEW_FILES_FAILED: &str = "Could not load every changed file";
pub fn review_list_item_sync_failed(number: u64) -> String {
    format!("Could not check pull request #{number} for updates")
}
pub const REVIEW_SYNC_FAULT: &str = "Pull request cache maintenance failed";
pub const REVIEW_DIAGNOSTICS: &str = "The provider reported problems loading the review";
pub const REVIEW_STATUS_HEAD_MOVED: &str =
    "The pull request changed while its checks were loading. Reload the review to see them.";
pub const REVIEW_LOAD_FAILED: &str = "Could not load the pull request review";
pub const REVIEW_EVENTS_FAILED: &str = "Could not load the pull request timeline";
pub const REVIEW_EVENTS_UNAVAILABLE: &str =
    "The pull request timeline is unavailable on this provider";
pub const REVIEW_CI_FINISHED_FAILED: &str = "Could not read the CI finished time";
pub const REVIEW_EVENT_TIME_INVALID: &str = "The pull request timeline has an unreadable time";
pub const REVIEW_SIDE_TIMELINE: &str = "Timeline";
pub const REVIEW_DETAIL_COMMITS: &str = "Commits";
pub fn review_event_line(actor: &str, summary: &str) -> String {
    format!("{actor} {summary}")
}
pub const REVIEW_EVENT_OPENED: &str = "opened this pull request";
pub const REVIEW_EVENT_COMMITS_PUSHED: &str = "pushed commits";
pub const REVIEW_EVENT_REVIEW_REQUESTED: &str = "requested a review";
pub const REVIEW_EVENT_REVIEWED: &str = "reviewed";
pub const REVIEW_EVENT_LABELED: &str = "added a label";
pub const REVIEW_EVENT_CI_FINISHED: &str = "CI finished";
pub const REVIEW_COMMENTS_FAILED: &str = "Could not load the pull request comments";
pub const REVIEW_DIFF_FAILED: &str = "Could not show the file diff";
pub const REVIEW_REPOSITORY_UNRESOLVED: &str =
    "The provider repository of this pull request could not be resolved";
pub const REVIEW_RUNTIME_UNAVAILABLE: &str = "The review runtime is not available";
pub const REVIEW_OPEN_FAILED: &str = "Could not open the pull request in the browser";
pub const REVIEW_OPEN_URL_MISSING: &str = "The pull request has no browsable web address";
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
pub const REVIEW_SIDE_DESCRIPTION: &str = "Description";
pub const REVIEW_SIDE_DETAILS: &str = "Details";
pub const REVIEW_SIDE_FETCHED: &str = "Fetched";
pub const REVIEW_DETAIL_BRANCHES: &str = "Branches";
pub const REVIEW_DETAIL_BASE: &str = "Base";
pub const REVIEW_DETAIL_FILES: &str = "Files";
pub const REVIEW_DETAIL_MERGEABILITY: &str = "Mergeability";
pub const REVIEW_DESCRIPTION_SHOW_MORE: &str = "Show more";
pub const REVIEW_DESCRIPTION_SHOW_LESS: &str = "Show less";
pub const REVIEW_NO_DESCRIPTION: &str = "No description";
pub const REVIEW_TAB_FILES: &str = "Files";
pub const REVIEW_FILES_EMPTY: &str = "This pull request changes no files";
pub const REVIEW_SELECT_FILE: &str = "Select a file to see its changes";
pub const REVIEW_PATCH_UNAVAILABLE: &str = "The provider did not return a patch for this file";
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

pub fn review_base_commit(short: &str) -> String {
    format!("@ {short}")
}

pub fn review_files_capped(missing: Option<u64>, limit: usize) -> String {
    match missing {
        Some(missing) => {
            format!(
                "{missing} changed files are not shown because at most {limit} files are loaded."
            )
        }
        None => {
            format!("Some changed files are not shown because at most {limit} files are loaded.")
        }
    }
}

pub fn review_opened(ago: &str) -> String {
    format!("opened {ago}")
}

pub fn review_merge_blocker_checks(failed: i64) -> String {
    if failed == 1 { "1 failing check".to_owned() } else { format!("{failed} failing checks") }
}

pub fn review_branch_copied(branch: &str) -> String {
    format!("Copied branch {branch}")
}

pub const REVIEW_MERGE_BLOCKER: &str = "Blocked by";
pub const REVIEW_MERGE_BLOCKER_DRAFT: &str = "Draft pull request";
pub const REVIEW_COPY_SOURCE_BRANCH: &str = "Copy source branch name";
pub const REVIEW_COPY_TARGET_BRANCH: &str = "Copy target branch name";
pub const REVIEW_BRANCH_COPY_FAILED: &str = "Could not copy the branch name";
pub const REVIEW_BRANCH_UNAVAILABLE: &str = "The branch name is not available yet";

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
pub const REVIEW_PREVIEW_RUNTIME_MISSING: &str = "Preview runtime not installed";
pub const REVIEW_PREVIEW_RUNTIME_INSTALLING: &str = "Installing the preview runtime";
pub const REVIEW_PREVIEW_BUILD_UNAVAILABLE: &str = "Preview unavailable in this build";
pub const REVIEW_PREVIEW_BUILD_UNAVAILABLE_DETAIL: &str =
    "This build ships without the preview runtime resources, so previews cannot run here.";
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
pub const REVIEW_SYNC_SAAS_DISABLED: &str = "Team sync is disabled for this workspace";
