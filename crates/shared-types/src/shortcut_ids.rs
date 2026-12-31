pub const OPEN_SHORTCUTS_ID: &str = "workspace-open-shortcuts";
pub const OPEN_COMMAND_PALETTE_ID: &str = "navigation-open-command-palette";
pub const REFRESH_REPOSITORY_ID: &str = "repo-refresh";
pub const FOCUS_SEARCH_ID: &str = "navigation-focus-search";
pub const FETCH_REPOSITORY_ID: &str = "repo-fetch";
pub const PULL_REPOSITORY_ID: &str = "repo-pull";
pub const PUSH_REPOSITORY_ID: &str = "repo-push";
pub const UNDO_REPOSITORY_ID: &str = "repo-undo";
pub const REDO_REPOSITORY_ID: &str = "repo-redo";
pub const COMMIT_STAGED_ID: &str = "repo-commit";
pub const CONFIRM_DIALOG_ID: &str = "workspace-confirm-dialog";
pub const CANCEL_DIALOG_ID: &str = "workspace-cancel-dialog";
pub const STAGE_SELECTED_ID: &str = "repo-stage-selected";
pub const UNSTAGE_SELECTED_ID: &str = "repo-unstage-selected";
pub const ZOOM_IN_ID: &str = "workspace-zoom-in";
pub const ZOOM_OUT_ID: &str = "workspace-zoom-out";
pub const ZOOM_RESET_ID: &str = "workspace-zoom-reset";
pub const NEW_TAB_ID: &str = "navigation-new-tab";
pub const CLOSE_TAB_ID: &str = "navigation-close-tab";
pub const MOVE_TAB_LEFT_ID: &str = "navigation-move-tab-left";
pub const MOVE_TAB_RIGHT_ID: &str = "navigation-move-tab-right";
pub const MOVE_COMMIT_UP_ID: &str = "repo-move-commit-up";
pub const MOVE_COMMIT_DOWN_ID: &str = "repo-move-commit-down";
pub const OPEN_SETTINGS_ID: &str = "workspace-open-settings";
pub const SHOW_REPOSITORY_ID: &str = "navigation-show-repository";
pub const SHOW_PULL_REQUESTS_ID: &str = "navigation-show-pull-requests";
pub const SHOW_AGENTS_ID: &str = "navigation-show-agents";
pub const REVIEW_NEXT_FILE_ID: &str = "review-next-file";
pub const REVIEW_PREVIOUS_FILE_ID: &str = "review-previous-file";
pub const REVIEW_NEXT_COMMIT_ID: &str = "review-next-commit";
pub const REVIEW_PREVIOUS_COMMIT_ID: &str = "review-previous-commit";
pub const REVIEW_ALL_CHANGES_ID: &str = "review-all-changes";
pub const REVIEW_SHOW_FILES_ID: &str = "review-mode-files";
pub const REVIEW_SHOW_CONSTELLATION_ID: &str = "review-mode-constellation";
pub const REVIEW_SHOW_FIT_ID: &str = "review-mode-fit";
pub const REVIEW_SHORTCUT_SHEET_ID: &str = "review-shortcut-sheet";
pub const REVIEW_NEXT_STACK_ID: &str = "review-next-stack";
pub const REVIEW_PREVIOUS_STACK_ID: &str = "review-previous-stack";
pub const REVIEW_TOGGLE_NODE_ID: &str = "review-toggle-node";
pub const REVIEW_FIT_ID: &str = "review-fit";
pub const REVIEW_NEXT_PULL_REQUEST_ID: &str = "review-next-pull-request";
pub const REVIEW_PREVIOUS_PULL_REQUEST_ID: &str = "review-previous-pull-request";
pub const REVIEW_TOGGLE_TREE_ID: &str = "review-toggle-tree";
pub const REVIEW_TOGGLE_REVIEWED_ID: &str = "review-toggle-reviewed";
pub const REVIEW_APPROVE_ID: &str = "review-approve";
pub const REVIEW_REQUEST_CHANGES_ID: &str = "review-request-changes";
pub const REVIEW_COMMENT_ID: &str = "review-comment";
pub const REVIEW_SUBMIT_ID: &str = "review-submit";
pub const REVIEW_MERGE_ID: &str = "review-merge";
pub const REVIEW_AUTO_MERGE_ID: &str = "review-auto-merge";
pub const DIFF_PREVIOUS_HUNK_ID: &str = "diff-previous-hunk";
pub const DIFF_NEXT_HUNK_ID: &str = "diff-next-hunk";
pub const TOGGLE_BLAME_ID: &str = "toggle-blame";
pub const PULL_REQUEST_APPROVE_ID: &str = "pull-requests-approve";
pub const ISSUE_START_WORK_ID: &str = "issues-start-work";
pub const ISSUE_GIVE_TO_AGENT_ID: &str = "issues-give-to-agent";
pub const ISSUE_OPEN_IN_PROVIDER_ID: &str = "issues-open-in-provider";
pub const TOGGLE_TERMINAL_ID: &str = "workspace-toggle-terminal";
pub const TOGGLE_TERMINAL_PANEL_ID: &str = "workspace-toggle-terminal-panel";

pub const SHORTCUT_IDS: [&str; 59] = [
    OPEN_SHORTCUTS_ID,
    OPEN_COMMAND_PALETTE_ID,
    REFRESH_REPOSITORY_ID,
    FOCUS_SEARCH_ID,
    FETCH_REPOSITORY_ID,
    PULL_REPOSITORY_ID,
    PUSH_REPOSITORY_ID,
    COMMIT_STAGED_ID,
    UNDO_REPOSITORY_ID,
    REDO_REPOSITORY_ID,
    CONFIRM_DIALOG_ID,
    CANCEL_DIALOG_ID,
    STAGE_SELECTED_ID,
    UNSTAGE_SELECTED_ID,
    ZOOM_IN_ID,
    ZOOM_OUT_ID,
    ZOOM_RESET_ID,
    NEW_TAB_ID,
    CLOSE_TAB_ID,
    MOVE_TAB_LEFT_ID,
    MOVE_TAB_RIGHT_ID,
    MOVE_COMMIT_UP_ID,
    MOVE_COMMIT_DOWN_ID,
    OPEN_SETTINGS_ID,
    SHOW_REPOSITORY_ID,
    SHOW_PULL_REQUESTS_ID,
    SHOW_AGENTS_ID,
    REVIEW_NEXT_FILE_ID,
    REVIEW_PREVIOUS_FILE_ID,
    REVIEW_NEXT_COMMIT_ID,
    REVIEW_PREVIOUS_COMMIT_ID,
    REVIEW_ALL_CHANGES_ID,
    REVIEW_SHOW_FILES_ID,
    REVIEW_SHOW_CONSTELLATION_ID,
    REVIEW_SHOW_FIT_ID,
    REVIEW_SHORTCUT_SHEET_ID,
    REVIEW_NEXT_STACK_ID,
    REVIEW_PREVIOUS_STACK_ID,
    REVIEW_TOGGLE_NODE_ID,
    REVIEW_FIT_ID,
    REVIEW_NEXT_PULL_REQUEST_ID,
    REVIEW_PREVIOUS_PULL_REQUEST_ID,
    REVIEW_TOGGLE_TREE_ID,
    REVIEW_TOGGLE_REVIEWED_ID,
    REVIEW_APPROVE_ID,
    REVIEW_REQUEST_CHANGES_ID,
    REVIEW_COMMENT_ID,
    REVIEW_SUBMIT_ID,
    REVIEW_MERGE_ID,
    REVIEW_AUTO_MERGE_ID,
    DIFF_PREVIOUS_HUNK_ID,
    DIFF_NEXT_HUNK_ID,
    TOGGLE_BLAME_ID,
    PULL_REQUEST_APPROVE_ID,
    ISSUE_START_WORK_ID,
    ISSUE_GIVE_TO_AGENT_ID,
    ISSUE_OPEN_IN_PROVIDER_ID,
    TOGGLE_TERMINAL_ID,
    TOGGLE_TERMINAL_PANEL_ID,
];

pub const RETIRED_SHORTCUT_IDS: [&str; 6] = [
    "review-next-step",
    "review-previous-step",
    "review-mode-comments",
    "navigation-show-home",
    "graph-commit-details",
    "navigation-open-global-search",
];
