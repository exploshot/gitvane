use shared_types::companion::CompanionCapability;
use std::fmt::Debug;

use crate::messages::MessageSeverity;
use crate::model::{
    ConsoleTab, ContextDirection, ContextIntent, FlowDecision, LineAnchor, PackageId, RunControl,
    StashRowAction, TerminalTabId,
};
use gitvane_core::dashboard_pull_requests::DashboardPullRequestFilter;
use gpui::SharedString;
use shared_types::AgentRunId;
use shared_types::RebaseAction;
use shared_types::settings_schema::SettingScope;
use workspace_runtime::dashboard_actions::RecentAction;

macro_rules! prefixed_id {
    ($name:ident, $prefix:ident = $value:literal, $key:ty) => {
        const $prefix: &str = $value;
        prefixed_id!($name, $prefix, $key);
    };
    ($name:ident, $prefix:expr, $key:ty) => {
        pub fn $name(key: $key) -> SharedString {
            SharedString::from(format!("{}{}", $prefix, key))
        }
    };
}

macro_rules! formatted_id {
    ($name:ident($($key:ident: $key_type:ty),*) -> $result:ty, $format:literal $(, $value:expr)*) => {
        pub fn $name($($key: $key_type),*) -> $result {
            format!($format $(, $value)*).into()
        }
    };
    ($selector:ident => $id:ident($($key:ident: $key_type:ty),*), $format:literal $(, $value:expr)*) => {
        formatted_id!($selector($($key: $key_type),*) -> String, $format $(, $value)*);

        pub fn $id($($key: $key_type),*) -> SharedString {
            $selector($($key),*).into()
        }
    };
}

pub const DASHBOARD_QUEUE_SCROLL_ID: &str = "dashboard-queue-scroll";
pub const DASHBOARD_RECENTS_SCROLL_ID: &str = "dashboard-recents-scroll";
pub const DASHBOARD_ACTIVITY_SCROLL_ID: &str = "dashboard-activity-scroll";
pub const DASHBOARD_ROWS_SELECTOR: &str = "dashboard-rows";
pub const DEPENDENCY_POLICY_DATE_ID: &str = "dependency-policy-date";
pub const QUEUE_SELECTOR: &str = "dashboard-queue";
pub const AUTOMATIC_REVIEW_ABOUT_ID: &str = "automatic-review-about";
pub const AGENT_TOOLS_ABOUT_ID: &str = "agent-tools-about";
pub const RULES_ABOUT_ID: &str = "repository-rules-about";
pub const RULES_EMPTY_SELECTOR: &str = "repository-rules-empty";
pub const RULE_ADD_ID: &str = "repository-rule-add";
pub const RULE_DIALOG_SELECTOR: &str = "repository-rule-dialog";
pub const RULE_INPUT_ID: &str = "repository-rule-input";
pub const RULE_SAVE_ID: &str = "repository-rule-save";
pub const RULE_CANCEL_ID: &str = "repository-rule-cancel";
pub const SKILLS_ABOUT_ID: &str = "repository-skills-about";
pub const SKILLS_EMPTY_SELECTOR: &str = "repository-skills-empty";
pub const SKILL_DIALOG_SELECTOR: &str = "repository-skill-dialog";
pub const SKILL_SWITCH_ID: &str = "repository-skill-switch";
pub const SKILL_CLOSE_ID: &str = "repository-skill-close";
pub const MCP_ABOUT_ID: &str = "repository-mcp-about";
pub const MCP_EMPTY_SELECTOR: &str = "repository-mcp-empty";
pub const SERVER_ADD_ID: &str = "repository-server-add";
pub const SERVER_DIALOG_SELECTOR: &str = "repository-server-dialog";
pub const SERVER_CONFIRM_SELECTOR: &str = "repository-server-confirm";
pub const SERVER_SWITCH_ID: &str = "repository-server-switch";
pub const SERVER_CLOSE_ID: &str = "repository-server-close";
pub const SERVER_SAVE_ID: &str = "repository-server-save";
pub const SERVER_CANCEL_ID: &str = "repository-server-cancel";
pub const SERVER_NAME_ID: &str = "repository-server-name";
pub const SERVER_TARGET_ID: &str = "repository-server-target";
pub const SERVER_ARGUMENTS_ID: &str = "repository-server-arguments";
pub const SERVER_VARIABLES_ID: &str = "repository-server-variables";
pub const INSTRUCTION_REMOVE_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: "repository-entry-remove-confirm",
    cancel_id: "repository-entry-remove-cancel",
    selector: "repository-entry-remove-confirmation",
};
pub const TRIAGE_KEYS_ID: &str = "triage-keys";
pub const QUEUE_FOOTER_ID: &str = "queue-footer";
pub const QUEUE_CONNECT_ID: &str = "queue-connect";
pub const QUEUE_TAKE_OFFLINE_ID: &str = "queue-take-offline";
pub const QUEUE_RELEASE_OFFLINE_ID: &str = "queue-release-offline";
pub const QUEUE_FOOTER_SELECTOR: &str = "queue-footer";
pub const QUEUE_EMPTY_SELECTOR: &str = "queue-empty";
pub const REPOSITORIES_PANEL_SELECTOR: &str = "repositories-panel";
pub const ACTIVITY_PANEL_SELECTOR: &str = "activity-panel";
pub const SOURCE_FORGE_ID: &str = "source-forge";
pub const SOURCE_MENU_FORGE_ID: &str = "source-menu-forge";
pub const FORGE_DIALOG_SELECTOR: &str = "forge-dialog";
pub const FORGE_EMPTY_SELECTOR: &str = "forge-empty";
pub const FORGE_LOADING_SELECTOR: &str = "forge-loading";
pub const FORGE_FAILED_SELECTOR: &str = "forge-failed";
pub const FORGE_RETRY_ID: &str = "forge-retry";
pub const FORGE_LIST_ID: &str = "forge-list";
pub const FORGE_SEARCH_ID: &str = "forge-search";
pub const FORGE_CONNECT_ID: &str = "forge-connect";
pub const FORGE_CLOSE_ID: &str = "forge-close";
pub const FORGE_BACK_ID: &str = "forge-back";
pub const FORGE_NEXT_ID: &str = "forge-next";
pub const FORGE_SKIP_ID: &str = "forge-skip";
pub const WELCOME_CONNECT_ID: &str = "welcome-connect";
pub const WELCOME_CLONE_ID: &str = "welcome-clone";
pub const WELCOME_OPEN_ID: &str = "welcome-open";
pub const FORGE_BROWSE_ID: &str = "forge-browse";
pub const FORGE_BODY_ID: &str = "forge-body";
pub const FORGE_MORE_ID: &str = "forge-more";
pub const FORGE_CLONE_SELECTED_ID: &str = "forge-clone-selected";
pub const SETTINGS_WIZARD_ID: &str = "settings-wizard";
pub const GUEST_IMAGE_LICENCES_ID: &str = "guest-image-licences";
pub const SORT_ACTIVITY_ID: &str = "sort-activity";
pub const SORT_NAME_ID: &str = "sort-name";
pub const REFRESH_ACTION_ID: &str = "refresh-repositories";
pub const TOAST_ACTION_ID: &str = "toast-action";
pub const TOAST_BESIDE_ACTION_ID: &str = "toast-beside-action";
pub const MESSAGE_ACTION_ID: &str = "message-action";
pub const MESSAGE_BESIDE_ACTION_ID: &str = "message-beside-action";
const MESSAGE_ACTION_SELECTOR_PREFIX: &str = "message-action-";
const TOAST_ACTION_SELECTOR_PREFIX: &str = "toast-action-";
pub const SHOW_ALL_ACTION_ID: &str = "show-all-repositories";
pub const SEARCH_FIELD_SELECTOR: &str = "recent-search";
pub const SWITCHER_ROWS_ID: &str = "switcher-rows";
pub const RECENTS_EMPTY_SELECTOR: &str = "recents-empty";
pub const RECENTS_OPEN_ID: &str = "recents-open";
pub const RECENTS_CLONE_ID: &str = "recents-clone";
pub const MESSAGE_TOAST_SELECTOR: &str = "message-toast";
pub const COPY_NOTICE_SELECTOR: &str = "copy-notice";
pub const TOAST_HOST_ID: &str = "toast-host";
pub const TOAST_MORE_ID: &str = "toast-more";
pub const TOAST_DETAILS_TEXT_ID: &str = "toast-details-text";
pub const FOOTER_MESSAGES_ID: &str = "footer-messages";
pub const FOOTER_MESSAGES_SELECTOR: &str = "footer-messages";
pub const FOOTER_SHORTCUTS_ID: &str = "footer-shortcuts";
pub const FOOTER_SHORTCUTS_SELECTOR: &str = "footer-shortcuts";
pub const KEY_ESCAPE: &str = "escape";
pub const FOOTER_UPDATE_ID: &str = "footer-update";
pub const UPDATE_DIALOG_SELECTOR: &str = "update-dialog";
pub const UPDATE_NOTES_ID: &str = "update-notes";
pub const UPDATE_SKIP_ID: &str = "update-skip";
pub const UPDATE_PRIMARY_ID: &str = "update-primary";
pub const UPDATE_CLOSE_ID: &str = "update-close";
pub const UPDATE_COPY_PROFILE_ID: &str = "update-copy-profile";
pub const CLI_LINK_ACTION_ID: &str = "cli-link-action";
pub const CLI_LINK_ROW_SELECTOR: &str = "settings-cli-link-row";
pub const UPDATE_TRY_AGAIN_ID: &str = "update-try-again";
pub const DATA_FOLDER_OPEN_ID: &str = "data-folder-open";
pub const DATA_FOLDER_TRY_AGAIN_ID: &str = "data-folder-try-again";
pub const DATA_FOLDER_QUIT_ID: &str = "data-folder-quit";
pub const UPDATE_RETRY_ID: &str = "update-retry";
pub const UPDATE_QUIT_ID: &str = "update-quit";
pub const UPDATE_GO_BACK_ID: &str = "update-go-back";
pub const UPDATE_CHANNEL_ROW_SELECTOR: &str = "update-channel-row";
formatted_id!(update_channel_id(index: usize) -> String, "update-channel-{index}");
pub const UPDATE_AUTOMATIC_ID: &str = "settings-update-automatic";
pub const UPDATE_CHECK_ID: &str = "settings-update-check";
pub const UPDATE_CHECK_ROW_SELECTOR: &str = "settings-update-check-row";
pub const TOOLBAR_COMPACT_COMMANDS_ID: &str = "toolbar-compact-commands";
pub const HOVERCARD_BRIDGE_ID: &str = "hovercard-bridge";
pub const KEY_ENTER: &str = "enter";
pub const KEY_A: &str = "a";
pub const KEY_SPACE: &str = "space";

pub fn is_destructive_dialog_cancel_key(key: &str) -> bool {
    matches!(key, KEY_ESCAPE | KEY_ENTER | KEY_SPACE)
}
pub const KEY_TAB: &str = "tab";
pub const KEY_SLASH: &str = "/";
pub const KEY_G: &str = "g";
pub const KEY_J: &str = "j";
pub const KEY_Z: &str = "z";
pub const KEY_C: &str = "c";
pub const KEY_D: &str = "d";
pub const KEY_V: &str = "v";
pub const KEY_K: &str = "k";
pub const KEY_UP: &str = "up";
pub const KEY_DOWN: &str = "down";
pub const KEY_MENU: &str = "menu";
pub const KEY_F10: &str = "f10";
pub const KEY_HOME: &str = "home";
pub const KEY_END: &str = "end";
pub const KEY_PAGE_UP: &str = "pageup";
pub const KEY_PAGE_DOWN: &str = "pagedown";
pub const FOOTER_DETACHED_SELECTOR: &str = "footer-detached";
pub const FOOTER_REVIEW_SELECTOR: &str = "footer-review";
pub const FOOTER_CHANGES_SELECTOR: &str = "footer-changes";
pub const FOOTER_UNAVAILABLE_SELECTOR: &str = "footer-unavailable";
pub const FOOTER_BRANCH_SELECTOR: &str = "footer-branch";
pub const FOOTER_FETCH_AGE_ID: &str = "footer-fetch-age";
pub const FOOTER_SYNC_SELECTOR: &str = "footer-sync";
pub const FOOTER_WARNING_ICON_SELECTOR: &str = "footer-warning-icon";
pub const STATUS_BAR_SELECTOR: &str = "status-bar";
pub const MESSAGE_LIST_ID: &str = "message-list";
pub const MESSAGE_ENTRIES_ID: &str = "message-entries";
pub const MESSAGE_LIST_SELECTOR: &str = "message-list";
pub const MESSAGE_EMPTY_SELECTOR: &str = "message-empty";
pub const MESSAGE_CLEAR_ID: &str = "message-clear";
pub const MESSAGE_CLEAR_SELECTOR: &str = "message-clear";
pub const MESSAGE_DISMISS_ID: &str = "message-dismiss";
pub const MESSAGE_COPY_ID: &str = "message-copy";
pub const DASHBOARD_QUEUE_COLUMN_SELECTOR: &str = "dashboard-queue-column";
pub const DASHBOARD_ASIDE_COLUMN_SELECTOR: &str = "dashboard-aside-column";
pub const RAIL_DASHBOARD_ID: &str = "rail-dashboard";
pub const RAIL_PULL_REQUESTS_ID: &str = "rail-pull-requests";
pub const RAIL_REPOSITORY_ID: &str = "rail-repository";
pub const RAIL_ACCOUNT_ID: &str = "rail-account";
pub const ACCOUNT_MANAGE_ID: &str = "account-manage";
const ACCOUNT_LINE_PREFIX: &str = "account-line-";
pub const SEARCH_TRIGGER_ID: &str = "search-trigger";
pub const TAB_MENU_ID: &str = "tab-menu";
const TAB_MENU_SELECTED_PREFIX: &str = "tab-menu-selected-";
const TAB_LOCAL_PREFIX: &str = "tab-local-";
const TAB_AGENTS_PREFIX: &str = "tab-agents-";
const TAB_REMOTE_HOST_PREFIX: &str = "tab-remote-host-";
const TAB_REMOTE_HEALTH_PREFIX: &str = "tab-remote-health-";
const TAB_UNAVAILABLE_PREFIX: &str = "tab-unavailable-";
const TAB_RESTORING_PREFIX: &str = "tab-restoring-";
pub const TAB_STRIP_SELECTOR: &str = "tab-strip";
pub const TAB_STRIP_SCROLL_ID: &str = "tab-strip-scroll";
pub const TAB_UNAVAILABLE_BODY_ID: &str = "tab-unavailable-body";
pub const TAB_RESTORING_BODY_ID: &str = "tab-restoring-body";
pub const WINDOW_MINIMIZE_ID: &str = "window-minimize";
pub const WINDOW_MAXIMIZE_ID: &str = "window-maximize";
pub const WINDOW_CLOSE_ID: &str = "window-close";
pub const NAV_BACK_ID: &str = "nav-back";
pub const NAV_FORWARD_ID: &str = "nav-forward";
pub const SOURCE_OPEN_ID: &str = "source-open";
pub const SOURCE_MENU_ID: &str = "source-menu";
pub const SOURCE_REMOTE_ID: &str = "source-remote";
pub const SOURCE_CLONE_ID: &str = "source-clone";
pub const SOURCE_DIALOG_SELECTOR: &str = "source-dialog";
pub const SOURCE_SUBMIT_ID: &str = "source-submit";
pub const SOURCE_DIALOG_CANCEL_ID: &str = "source-dialog-cancel";
pub const SOURCE_BROWSE_ID: &str = "source-browse";
pub const SOURCE_MANUAL_ID: &str = "source-manual";
pub const SOURCE_BACK_ID: &str = "source-back";
pub const SOURCE_LIST_ID: &str = "source-list";
pub const SOURCE_EMPTY_SELECTOR: &str = "source-empty";
pub const FILE_LIST_TRUNCATED_SELECTOR: &str = "file-list-truncated";
pub const FILE_SELECTOR_ID: &str = "file-selector";
pub const SOURCE_PARENT_ID: &str = "source-parent";
pub const SOURCE_CONNECT_ID: &str = "source-connect";
pub const SOURCE_NO_SESSION_SELECTOR: &str = "source-no-session";

const REPOSITORY_CARD_PREFIX: &str = "repository-card-";
const QUEUE_FILTER_PREFIX: &str = "queue-filter-";
const QUEUE_ROW_PREFIX: &str = "queue-row-";
const QUEUE_ACTION_PREFIX: &str = "queue-action-";
const ACTIVITY_ACTION_PREFIX: &str = "activity-action-";
const UNAVAILABLE_STATE_PREFIX: &str = "unavailable-state-";
const REPOSITORY_OPEN_PREFIX: &str = "repository-open-";
const REPOSITORY_RESUME_PREFIX: &str = "repository-resume-";
const REPOSITORY_CURRENT_PREFIX: &str = "repository-current-";
const REPOSITORY_REGRANT_PREFIX: &str = "repository-regrant-";
const REPOSITORY_RELOCATE_PREFIX: &str = "repository-relocate-";
const REPOSITORY_REOPEN_PREFIX: &str = "repository-reopen-";
const REPOSITORY_REMOVE_PREFIX: &str = "repository-remove-";
const FOOTER_BADGE_PREFIX: &str = "footer-badge-";
const MESSAGE_ENTRY_PREFIX: &str = "message-entry-";
const MESSAGE_DISMISS_PREFIX: &str = "message-dismiss-";
const MESSAGE_COPY_PREFIX: &str = "message-copy-";
const MESSAGE_TIME_PREFIX: &str = "message-time-";
const MESSAGE_COUNT_PREFIX: &str = "message-count-";

formatted_id!(queue_filter_selector(index: usize) -> String, "{QUEUE_FILTER_PREFIX}{index}");
formatted_id!(queue_row_selector(index: usize) -> String, "{QUEUE_ROW_PREFIX}{index}");
formatted_id!(queue_action_selector(index: usize) -> String, "{QUEUE_ACTION_PREFIX}{index}");
formatted_id!(activity_action_selector(slug: &str, index: usize) -> String, "{ACTIVITY_ACTION_PREFIX}{slug}-{index}");
formatted_id!(repository_card_selector => repository_card_id(path: &str), "{REPOSITORY_CARD_PREFIX}{path}");
prefixed_id!(repository_pin_id, REPOSITORY_PIN_PREFIX = "repository-pin-", &str);
formatted_id!(unavailable_state_selector(path: &str) -> String, "{UNAVAILABLE_STATE_PREFIX}{path}");
formatted_id!(repository_current_selector(path: &str) -> String, "{REPOSITORY_CURRENT_PREFIX}{path}");

pub fn repository_action_selector(path: &str, action: RecentAction) -> String {
    let prefix = match action {
        RecentAction::Open => REPOSITORY_OPEN_PREFIX,
        RecentAction::Resume => REPOSITORY_RESUME_PREFIX,
        RecentAction::Regrant => REPOSITORY_REGRANT_PREFIX,
        RecentAction::Relocate => REPOSITORY_RELOCATE_PREFIX,
        RecentAction::ReopenRemote => REPOSITORY_REOPEN_PREFIX,
        RecentAction::Remove => REPOSITORY_REMOVE_PREFIX,
    };
    format!("{prefix}{path}")
}

formatted_id!(footer_badge_selector(severity: MessageSeverity) -> String, "{FOOTER_BADGE_PREFIX}{}", severity.slug());
formatted_id!(message_entry_selector(id: u64) -> String, "{MESSAGE_ENTRY_PREFIX}{id}");
formatted_id!(message_dismiss_selector(id: u64) -> String, "{MESSAGE_DISMISS_PREFIX}{id}");
formatted_id!(message_copy_selector(id: u64) -> String, "{MESSAGE_COPY_PREFIX}{id}");
formatted_id!(message_time_selector(id: u64) -> String, "{MESSAGE_TIME_PREFIX}{id}");
formatted_id!(message_count_selector(id: u64) -> String, "{MESSAGE_COUNT_PREFIX}{id}");
formatted_id!(message_action_selector(id: u64) -> String, "{MESSAGE_ACTION_SELECTOR_PREFIX}{id}");
formatted_id!(toast_action_selector(id: u64) -> String, "{TOAST_ACTION_SELECTOR_PREFIX}{id}");
prefixed_id!(toast_card_id, TOAST_CARD_PREFIX = "toast-card-", u64);
formatted_id!(toast_details_selector(id: u64) -> String, "{TOAST_DETAILS_PREFIX}{id}");
prefixed_id!(toast_details_id, TOAST_DETAILS_PREFIX = "toast-details-", u64);
formatted_id!(toast_dismiss_selector(id: u64) -> String, "{TOAST_DISMISS_PREFIX}{id}");
prefixed_id!(toast_dismiss_id, TOAST_DISMISS_PREFIX = "toast-dismiss-", u64);
prefixed_id!(tab_repository_id, TAB_REPOSITORY_PREFIX = "tab-repository-", usize);
prefixed_id!(tab_close_id, TAB_CLOSE_PREFIX = "tab-close-", usize);
formatted_id!(tab_menu_selected_selector(index: usize) -> String, "{TAB_MENU_SELECTED_PREFIX}{index}");
prefixed_id!(view_menu_item_id, VIEW_MENU_ITEM_PREFIX = "view-menu-item-", &str);
prefixed_id!(tab_menu_repository_id, TAB_MENU_REPOSITORY_PREFIX = "tab-menu-repository-", usize);
formatted_id!(tab_agents_selector(index: usize) -> String, "{TAB_AGENTS_PREFIX}{index}");
formatted_id!(tab_local_selector(index: usize) -> String, "{TAB_LOCAL_PREFIX}{index}");
formatted_id!(tab_remote_host_selector(index: usize) -> String, "{TAB_REMOTE_HOST_PREFIX}{index}");
formatted_id!(tab_remote_health_selector(index: usize) -> String, "{TAB_REMOTE_HEALTH_PREFIX}{index}");
formatted_id!(tab_unavailable_selector(index: usize) -> String, "{TAB_UNAVAILABLE_PREFIX}{index}");
formatted_id!(tab_restoring_selector(index: usize) -> String, "{TAB_RESTORING_PREFIX}{index}");

pub const PR_EMPTY_SELECTOR: &str = "pull-request-empty";
pub const PR_BROWSER_LIST_ID: &str = "pr-browser-list";
pub const SCROLLBAR_SUFFIX: &str = "scrollbar";
pub const SCROLL_FRAME_SUFFIX: &str = "scroll-frame";
pub const TOAST_SCROLL_ID: &str = "toast-scroll";
pub const CONTEXT_MENU_SCROLL_ID: &str = "context-menu-scroll";
pub const SCROLLBAR_OVERLAY_SELECTOR: &str = "scrollbar-overlay";
pub const PR_BROWSER_ID: &str = "pull-request-browser";
pub const PR_SEARCH_ID: &str = "pull-request-search";
pub const PR_SAVED_SCROLL_ID: &str = "pull-request-saved-scroll";
pub const PR_MULTIPLAN_CONTENT_ID: &str = "pull-request-multiplan-content";
pub const PR_MULTIPLAN_SCROLL_ID: &str = "pull-request-multiplan-scroll";
pub const PR_DETAIL_SPLIT_HANDLE_ID: &str = "pull-request-detail-split-handle";
pub const PR_NAV_SPLIT_HANDLE_ID: &str = "pull-request-nav-split-handle";
pub const PR_NAV_SELECTOR: &str = "pull-request-nav";
pub const PR_LOCAL_NAV_ID: &str = "pull-request-local-nav";
pub const PR_LOCAL_EMPTY_SELECTOR: &str = "pull-request-local-empty";
pub const PR_LOCAL_ROW_PREFIX: &str = "pull-request-local-row-";
pub const PR_SYNC_ACTION_ID: &str = "pull-request-sync";
pub const PR_FILTERS_ID: &str = "pull-request-filters";
pub const PR_HEADER_SAVE_VIEW_ID: &str = "pull-request-header-save-view";
pub const PR_HEADER_OVERFLOW_ID: &str = "pull-request-header-overflow";
pub const PR_HEADER_SCOPE_ID: &str = "pull-request-header-scope";
pub const PR_HEADER_SORT_ID: &str = "pull-request-header-sort";
pub const PR_SORT_OPTION_PREFIX: &str = "pull-request-sort-option-";
pub const PR_FILTER_POPOVER_SELECTOR: &str = "pull-request-filter-popover";
pub const PR_FILTER_DRAFTS_ID: &str = "pull-request-filter-drafts";
pub const PR_FILTER_CLEAR_ID: &str = "pull-request-filter-clear";
pub const PR_FILTER_APPLY_ID: &str = "pull-request-filter-apply";
pub const PR_FILTER_SAVE_VIEW_ID: &str = "pull-request-filter-save-view";
pub const PR_NOTICES_ID: &str = "pull-request-notices";
pub const PR_HIDDEN_COUNT_SELECTOR: &str = "pull-request-hidden-count";

prefixed_id!(
    pull_request_filter_chip_id,
    PR_FILTER_CHIP_PREFIX = "pull-request-filter-chip-",
    usize
);
const CONSENT_DETAIL_PREFIX: &str = "consent-detail-";

formatted_id!(consent_detail_selector(label: &str) -> String, "{CONSENT_DETAIL_PREFIX}{label}");

pub const CONSENT_DIALOG_SELECTOR: &str = "consent-dialog";
pub const CONSENT_APPROVE_ID: &str = "consent-approve";
pub const COMPANION_MODAL_SELECTOR: &str = "companion-modal";
pub const COMPANION_MODAL_BODY_ID: &str = "companion-modal-body";
pub const COMPANION_MODAL_CLOSE_ID: &str = "companion-modal-close";
pub const COMPANION_REMOVE_ID: &str = "companion-remove";
pub const COMPANION_ALLOW_ALL_ID: &str = "companion-allow-all";
pub const COMPANION_NEW_CODE_ID: &str = "companion-new-code";
pub const COMPANION_CONFIRM_PHONE_ID: &str = "companion-confirm-phone";
pub const COMPANION_DECLINE_PHONE_ID: &str = "companion-decline-phone";
pub const CONSENT_ARTIFACT_DIGEST_ID: &str = "consent-artifact-digest";
pub const CONSENT_RESOURCE_DIGEST_ID: &str = "consent-resource-digest";
pub const CONSENT_DECLINE_ID: &str = "consent-decline";

pub const MULTIPLAN_TAB_ID: &str = "multiplan-tab";
pub const MULTIPLAN_NEW_ID: &str = "multiplan-new";
pub const MULTIPLAN_VIEW_SELECTOR: &str = "multiplan-view";
pub const MULTIPLAN_EMPTY_SELECTOR: &str = "multiplan-empty";
pub const MULTIPLAN_TOTALS_SELECTOR: &str = "multiplan-totals";
pub const MULTIPLAN_APPROVAL_SELECTOR: &str = "multiplan-approval";
pub const MULTIPLAN_SUMMARY_SELECTOR: &str = "multiplan-summary";
pub const MULTIPLAN_HINT_SELECTOR: &str = "multiplan-approve-hint";
pub const MULTIPLAN_CONFIRM_ID: &str = "multiplan-confirm";
pub const MULTIPLAN_AGENT_QUESTIONS_TOGGLE_ID: &str = "multiplan-agent-questions-toggle";
pub const MULTIPLAN_APPROVE_ID: &str = "multiplan-approve";
pub const MULTIPLAN_START_ID: &str = "multiplan-start";
pub const MULTIPLAN_OPEN_PR_ID: &str = "multiplan-open-pr";
pub const MULTIPLAN_REFRESH_ID: &str = "multiplan-refresh";
pub const MULTIPLAN_CYCLE_FROM_PREFIX: &str = "multiplan-cycle-from-";
pub const MULTIPLAN_CYCLE_TO_PREFIX: &str = "multiplan-cycle-to-";
pub const MULTIPLAN_DELETE_ID: &str = "multiplan-delete";
pub const MULTIPLAN_DELETE_CONFIRM_ID: &str = "multiplan-delete-confirm";
pub const MULTIPLAN_DELETE_CANCEL_ID: &str = "multiplan-delete-cancel";
pub const MULTIPLAN_DELETE_CONFIRM_SELECTOR: &str = "multiplan-delete-confirmation";
pub const MULTIPLAN_DELETE_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: MULTIPLAN_DELETE_CONFIRM_ID,
    cancel_id: MULTIPLAN_DELETE_CANCEL_ID,
    selector: MULTIPLAN_DELETE_CONFIRM_SELECTOR,
};
pub const MULTIPLAN_REVISION_SLIDER_ID: &str = "multiplan-revision-slider";
pub const MULTIPLAN_REVISION_SELECTOR: &str = "multiplan-revision";
pub const MULTIPLAN_NEARBY_SELECTOR: &str = "multiplan-nearby";
pub const MULTIPLAN_TITLE_ID: &str = "multiplan-title";
pub const MULTIPLAN_PANEL_BRANCH_SELECTOR: &str = "multiplan-panel-branch";
pub const MULTIPLAN_GOAL_SELECTOR: &str = "multiplan-goal";
pub const MULTIPLAN_GOAL_ID: &str = "multiplan-goal-input";
pub const MULTIPLAN_GOAL_APPLY_ID: &str = "multiplan-goal-apply";
pub const MULTIPLAN_WINDOW_SELECTOR: &str = "multiplan-window";
pub const MULTIPLAN_WINDOW_START_ID: &str = "multiplan-window-start";
pub const MULTIPLAN_WINDOW_END_ID: &str = "multiplan-window-end";
pub const MULTIPLAN_WINDOW_ZONE_ID: &str = "multiplan-window-zone";
pub const MULTIPLAN_WINDOW_DAY_PREFIX: &str = "multiplan-window-day-";
pub const MULTIPLAN_WINDOW_CHIP_ID: &str = "multiplan-window-chip";
pub const MULTIPLAN_GOAL_OPEN_ID: &str = "multiplan-goal-open";
pub const MULTIPLAN_GOAL_CANCEL_ID: &str = "multiplan-goal-cancel";
pub const MULTIPLAN_NEARBY_ROW_PREFIX: &str = "multiplan-nearby-row-";
pub const MULTIPLAN_RETRY_ID: &str = "multiplan-retry";
pub const MULTIPLAN_CREATE_ID: &str = "multiplan-create";
pub const MULTIPLAN_ADD_PRS_ID: &str = "multiplan-add-prs";
pub const MULTIPLAN_WINDOW_ENABLED_ID: &str = "multiplan-window-enabled";
pub const MULTIPLAN_STACK_OPEN_ID: &str = "multiplan-stack-open";
pub const MULTIPLAN_STACK_CANCEL_ID: &str = "multiplan-stack-cancel";
pub const MULTIPLAN_WINDOW_APPLY_ID: &str = "multiplan-window-apply";
pub const MULTIPLAN_GRAPH_SELECTOR: &str = "multiplan-graph";
pub const MULTIPLAN_SIDE_SCROLL_ID: &str = "multiplan-side-scroll";
pub const MULTIPLAN_QUEUE_SELECTOR: &str = "multiplan-queue";
pub const MULTIPLAN_QUEUE_SEARCH_ID: &str = "multiplan-queue-search";
pub const MULTIPLAN_QUEUE_LIST_ID: &str = "multiplan-queue-list";
pub const MULTIPLAN_NEARBY_LIST_ID: &str = "multiplan-nearby-list";
pub const MULTIPLAN_QUEUE_TOGGLE_ID: &str = "multiplan-queue-toggle";
pub const MULTIPLAN_QUEUE_ROW_PREFIX: &str = "multiplan-queue-row-";
pub const MULTIPLAN_QUEUE_ACTION_PREFIX: &str = "multiplan-queue-action-";
pub const MULTIPLAN_ADD_PREFIX: &str = "multiplan-add-";
pub const MULTIPLAN_TAKE_OFFLINE_ID: &str = "multiplan-take-offline";
pub const MULTIPLAN_RELEASE_OFFLINE_ID: &str = "multiplan-release-offline";
pub const MULTIPLAN_ADD_SELECTED_ID: &str = "multiplan-add-selected";
pub const MULTIPLAN_SWITCH_PREFIX: &str = "multiplan-switch-";
pub const MULTIPLAN_STACK_CHOICE_PREFIX: &str = "multiplan-stack-choice-";
pub const MULTIPLAN_LENS_PREFIX: &str = "multiplan-lens-";
pub const MULTIPLAN_LENS_ROW_ID: &str = "multiplan-lens-row";
pub const MULTIPLAN_NODE_PREFIX: &str = "multiplan-node-";
pub const MULTIPLAN_FOCUS_SELECTOR: &str = "multiplan-focus";
pub const MULTIPLAN_FOCUS_WAITS_PREFIX: &str = "multiplan-focus-waits-";
pub const MULTIPLAN_FOCUS_UNBLOCKS_PREFIX: &str = "multiplan-focus-unblocks-";
pub const MULTIPLAN_FOCUS_OPEN_ID: &str = "multiplan-focus-open";
pub const MULTIPLAN_FOCUS_DETAILS_ID: &str = "multiplan-focus-details";
pub const MULTIPLAN_FOCUS_CLEAR_ID: &str = "multiplan-focus-clear";
pub const MULTIPLAN_PRESENCE_PREFIX: &str = "multiplan-presence-";
pub const MULTIPLAN_CURSOR_PREFIX: &str = "multiplan-cursor-";
pub const MULTIPLAN_POINTER_SHOW_ID: &str = "multiplan-pointer-show";
pub const MULTIPLAN_POINTER_HIDE_ID: &str = "multiplan-pointer-hide";
pub const MULTIPLAN_OVERLAY_ID: &str = "multiplan-presence-overlay";
pub const MULTIPLAN_DEPENDS_LINK_PREFIX: &str = "multiplan-depends-";
pub const MULTIPLAN_UNBLOCKS_LINK_PREFIX: &str = "multiplan-unblocks-";
pub const MULTIPLAN_CLOSE_ID: &str = "multiplan-close";
pub const MULTIPLAN_PREVIOUS_ID: &str = "multiplan-previous";
pub const MULTIPLAN_NEXT_ID: &str = "multiplan-next";
pub const MULTIPLAN_UNDO_ID: &str = "multiplan-undo";
pub const MULTIPLAN_RENAME_ID: &str = "multiplan-rename";
pub const MULTIPLAN_EDITOR_SELECTOR: &str = "multiplan-editor";
pub const MULTIPLAN_FIELD_PREFIX: &str = "multiplan-field-";
pub const MULTIPLAN_FIELD_SAVE_ID: &str = "multiplan-field-save";
pub const MULTIPLAN_FIELD_CANCEL_ID: &str = "multiplan-field-cancel";
pub const MULTIPLAN_PR_RENAME_PREFIX: &str = "multiplan-pr-rename-";
pub const MULTIPLAN_PR_REMOVE_PREFIX: &str = "multiplan-pr-remove-";
pub const MULTIPLAN_PR_LINK_PREFIX: &str = "multiplan-pr-link-";
pub const MULTIPLAN_PR_ORDER_PREFIX: &str = "multiplan-pr-order-";
pub const MULTIPLAN_PR_UNORDER_PREFIX: &str = "multiplan-pr-unorder-";
pub const MULTIPLAN_PR_GROUP_PREFIX: &str = "multiplan-pr-group-";
pub const MULTIPLAN_PR_SIZE_PREFIX: &str = "multiplan-pr-size-";
pub const MULTIPLAN_PR_ESTIMATE_PREFIX: &str = "multiplan-pr-estimate-";
pub const MULTIPLAN_CHOICES_ID: &str = "multiplan-choices";
pub const MULTIPLAN_GROUP_NEW_ID: &str = "multiplan-group-new";
pub const MULTIPLAN_GROUP_RENAME_ID: &str = "multiplan-group-rename";
pub const MULTIPLAN_STEP_ADD_ID: &str = "multiplan-step-add";
pub const MULTIPLAN_STEP_DONE_PREFIX: &str = "multiplan-step-done-";
pub const MULTIPLAN_STEP_RENAME_PREFIX: &str = "multiplan-step-rename-";
pub const MULTIPLAN_STEP_UP_PREFIX: &str = "multiplan-step-up-";
pub const MULTIPLAN_STEP_DOWN_PREFIX: &str = "multiplan-step-down-";
pub const MULTIPLAN_STEP_REMOVE_PREFIX: &str = "multiplan-step-remove-";
pub const MULTIPLAN_NEW_PR_TITLE_ID: &str = "multiplan-new-pr-title";
pub const MULTIPLAN_REPOSITORIES_ID: &str = "multiplan-repositories";
pub const MULTIPLAN_REPOSITORY_PREFIX: &str = "multiplan-repository-";
pub const MULTIPLAN_NEW_PR_ID: &str = "multiplan-new-pr";

formatted_id!(prefixed_id(prefix: &str, id: &str) -> SharedString, "{prefix}{id}");

const PR_FILTER_PREFIX: &str = "pull-request-filter-";
const PR_ROW_PREFIX: &str = "pull-request-row-";
const PR_REVIEWER_INFIX: &str = "-reviewer-";
const PR_ASSIGNEE_INFIX: &str = "-assignee-";
const PR_REVIEWER_TEAM: &str = "team";
const PR_REVIEWER_USER: &str = "user";
const PR_CI_SUFFIX: &str = "-ci";
const PR_AUTHOR_SUFFIX: &str = "-author";

pub fn pull_request_filter_selector(filter: DashboardPullRequestFilter) -> String {
    let name = match filter {
        DashboardPullRequestFilter::All => "all",
        DashboardPullRequestFilter::ReviewRequested => "review",
        DashboardPullRequestFilter::Authored => "authored",
    };
    format!("{PR_FILTER_PREFIX}{name}")
}

prefixed_id!(pull_request_sort_option_id, PR_SORT_OPTION_PREFIX, usize);

pub fn pull_request_filter_id(filter: DashboardPullRequestFilter) -> SharedString {
    SharedString::from(pull_request_filter_selector(filter))
}

formatted_id!(pull_request_row_selector => pull_request_row_id(key: &str), "{PR_ROW_PREFIX}{key}");
prefixed_id!(
    pull_request_stack_toggle_id,
    PR_STACK_TOGGLE_PREFIX = "pull-request-stack-toggle-",
    &str
);

pub fn pull_request_reviewer_id(key: &str, team: bool, login: &str) -> SharedString {
    let kind = if team { PR_REVIEWER_TEAM } else { PR_REVIEWER_USER };
    SharedString::from(format!("{PR_ROW_PREFIX}{key}{PR_REVIEWER_INFIX}{kind}-{login}"))
}

formatted_id!(pull_request_assignee_id(key: &str, login: &str) -> SharedString, "{PR_ROW_PREFIX}{key}{PR_ASSIGNEE_INFIX}{login}");

pub const PR_HOVERCARD_ID: &str = "pr-hovercard";
pub const PR_HOVERCARD_OPEN_ID: &str = "pr-hovercard-open";
pub const PR_HOVERCARD_NUMBER_ID: &str = "pr-hovercard-number";
pub const PR_HOVERCARD_BROWSER_ID: &str = "pr-hovercard-browser";
const PR_BADGE_PREFIX: &str = "pr-badge-";

formatted_id!(pull_request_badge_id(key: &str) -> SharedString, "{PR_BADGE_PREFIX}{key}");
formatted_id!(stack_badge_focus_id(row_id: &str, key: &str) -> SharedString, "{row_id}/{}", pull_request_badge_id(key));
formatted_id!(pull_request_author_id(key: &str) -> SharedString, "{PR_ROW_PREFIX}{key}{PR_AUTHOR_SUFFIX}");
formatted_id!(pull_request_ci_badge_id(key: &str) -> SharedString, "{PR_BADGE_PREFIX}{key}{PR_CI_SUFFIX}");
formatted_id!(pull_request_ci_id(key: &str) -> SharedString, "{PR_ROW_PREFIX}{key}{PR_CI_SUFFIX}");

pub const FOOTER_JOBS_ID: &str = "footer-jobs";
pub const FOOTER_JOBS_SELECTOR: &str = "footer-jobs";
pub const JOBS_PANEL_SELECTOR: &str = "jobs-panel";
pub const FOOTER_PROFILE_WRITER_SELECTOR: &str = "footer-profile-writer";
pub const FOOTER_ENGINE_METRICS_SELECTOR: &str = "footer-engine-metrics";
pub const SHORTCUTS_MODAL_SELECTOR: &str = "shortcuts-modal";
pub const SHORTCUTS_BODY_ID: &str = "shortcuts-body";
pub const SHORTCUTS_BODY_SELECTOR: &str = "shortcuts-body";
pub const SHORTCUTS_CLOSE_ID: &str = "shortcuts-close";
pub const SHORTCUTS_CLOSE_SELECTOR: &str = "shortcuts-close";
pub const SHORTCUTS_FILTER_SELECTOR: &str = "shortcuts-filter";
pub const SHORTCUTS_EMPTY_SELECTOR: &str = "shortcuts-empty";
pub const PALETTE_SELECTOR: &str = "command-palette";
pub const PALETTE_LIST_ID: &str = "command-palette-list";
pub const PALETTE_BODY_ID: &str = "command-palette-body";
pub const PALETTE_FILTER_ID: &str = "command-palette-filter";
pub const PALETTE_FILTER_SELECTOR: &str = "command-palette-filter";
pub const PALETTE_EMPTY_SELECTOR: &str = "command-palette-empty";
pub const PALETTE_HINT_SELECTOR: &str = "command-palette-hint";
const PALETTE_ROW_PREFIX: &str = "command-palette-row-";
const JOB_ROW_PREFIX: &str = "job-row-";
const SHORTCUT_ROW_PREFIX: &str = "shortcut-row-";
const JOB_ACTION_PREFIX: &str = "job-action-";
const SHORTCUT_GROUP_PREFIX: &str = "shortcut-group-";
const REVIEW_FIXED_ROW_PREFIX: &str = "review-fixed-";

prefixed_id!(job_cancel_id, JOB_CANCEL_PREFIX = "job-cancel-", u64);
formatted_id!(job_cancel_selector(id: u64) -> String, "{JOB_CANCEL_PREFIX}{id}");
formatted_id!(job_action_id(id: u64, index: usize) -> SharedString, "{JOB_ACTION_PREFIX}{id}-{index}");
formatted_id!(job_action_selector(id: u64, index: usize) -> String, "{JOB_ACTION_PREFIX}{id}-{index}");
prefixed_id!(job_open_id, JOB_OPEN_PREFIX = "job-open-", u64);
formatted_id!(job_open_selector(id: u64) -> String, "{JOB_OPEN_PREFIX}{id}");
formatted_id!(job_row_selector(id: u64) -> String, "{JOB_ROW_PREFIX}{id}");
formatted_id!(shortcut_row_selector(id: &str) -> String, "{SHORTCUT_ROW_PREFIX}{id}");
formatted_id!(review_fixed_row_id(id: &str) -> String, "{REVIEW_FIXED_ROW_PREFIX}{id}");
formatted_id!(account_line_selector(index: usize) -> String, "{ACCOUNT_LINE_PREFIX}{index}");
formatted_id!(palette_row_selector(id: &str) -> String, "{PALETTE_ROW_PREFIX}{id}");
formatted_id!(shortcut_group_selector(group: &str) -> String, "{SHORTCUT_GROUP_PREFIX}{group}");

pub const REPOSITORY_VIEW_SELECTOR: &str = "repository-view";

pub const REPOSITORY_SWITCHER_ID: &str = "repository-switcher";
pub const BACK_TO_PARENT_ID: &str = "repository-back-to-parent";
pub const REPOSITORY_OPEN_ID: &str = "repository-switcher-open";
pub const REPOSITORY_DASHBOARD_ID: &str = "repository-switcher-dashboard";
pub const HISTORY_CUT_SELECTOR: &str = "history-cut";
pub const HISTORY_CUT_UNSHALLOW_ID: &str = "history-cut-unshallow";
pub const SWITCHER_EMPTY_SELECTOR: &str = "switcher-empty";
pub const SWITCHER_TITLE_SELECTOR: &str = "switcher-title";
pub const BRANCH_SWITCHER_ID: &str = "branch-switcher";
pub const VIEW_HISTORY_ID: &str = "view-history";
pub const VIEW_MENU_ID: &str = "view-menu";
pub const REMOTES_SWITCHER_ID: &str = "toolbar-remotes";
pub const SHELL_STAGE_SELECTOR: &str = "shell-stage";
pub const REPOSITORY_TOOLBAR_SELECTOR: &str = "repository-toolbar";
pub const REPOSITORY_CENTRE_SELECTOR: &str = "repository-centre";
pub const REPOSITORY_SIDEBAR_SELECTOR: &str = "repository-sidebar";
pub const REPOSITORY_SIDEBAR_SCROLL_ID: &str = "repository-sidebar-scroll";
pub const REPOSITORY_SIDEBAR_CURSOR_ID: &str = "repository-sidebar-cursor";
pub const SIDEBAR_TOGGLE_ID: &str = "sidebar-toggle";
pub const SIDEBAR_NEW_BRANCH_ID: &str = "sidebar-new-branch";
pub const SIDEBAR_HEAD_CHIP_ID: &str = "sidebar-head-chip";
pub const SIDEBAR_HEADER_SELECTOR: &str = "sidebar-header";
pub const SIDEBAR_SECTION_PREFIX: &str = "sidebar-section";
pub const SIDEBAR_STICKY_SECTION_PREFIX: &str = "sidebar-sticky-section";
pub const SIDEBAR_FILTER_ID: &str = "sidebar-filter";
pub const SIDEBAR_FILTER_SELECTOR: &str = "sidebar-filter";
pub const SIDEBAR_EMPTY_SELECTOR: &str = "sidebar-empty";
pub const SPLIT_HANDLE_ID: &str = "sidebar-split-handle";
pub const DIFF_RESIZE_HANDLE_ID: &str = "diff-resize-handle";
formatted_id!(split_line_selector(handle_id: &str) -> String, "{handle_id}-line");
formatted_id!(split_hit_selector(handle_id: &str) -> String, "{handle_id}-hit");
pub const DIFF_FOCUS_ID: &str = "diff-focus";
pub const DIFF_CLOSE_ID: &str = "diff-close";
pub const DIFF_EDIT_ID: &str = "diff-edit";
pub const DIFF_MODE_FILE_ID: &str = "diff-mode-file";
pub const DIFF_BLAME_ID: &str = "diff-blame";
pub const DIFF_BLAME_UNAVAILABLE_ID: &str = "diff-blame-unavailable";
pub const DIFF_HISTORY_ID: &str = "diff-history";
pub const DIFF_WHITESPACE_ID: &str = "diff-whitespace";
pub const DIFF_WRAP_ID: &str = "diff-wrap";
pub const DIFF_MORE_ID: &str = "diff-more";
formatted_id!(diff_more_selected(id: &str) -> String, "{id}-selected");
pub const DIFF_PATH_ID: &str = "diff-path";
pub const FILE_VIEW_ID: &str = "file-view";
pub const FILE_VIEW_SELECTOR: &str = "file-view-panel";
pub const FILE_VIEW_INPUT_SELECTOR: &str = "file-view-input";
pub const SOURCE_EDITOR_SELECTOR: &str = "source-editor-panel";
pub const SOURCE_SAVE_ID: &str = "source-save";
pub const SOURCE_CANCEL_ID: &str = "source-cancel";
pub const SOURCE_RELOAD_ID: &str = "source-reload";
pub const INSPECTOR_SPLIT_HANDLE_ID: &str = "inspector-split-handle";
pub const INSPECTOR_TOGGLE_ID: &str = "inspector-toggle";
pub const INSPECTOR_SELECTOR: &str = "inspector";
pub const REPOSITORY_UNAVAILABLE_SELECTOR: &str = "repository-unavailable";
pub const REPOSITORY_RECOVERY_REOPEN_SELECTOR: &str = "repository-recovery-reopen-action";
pub const REPOSITORY_RECOVERY_LOCATE_SELECTOR: &str = "repository-recovery-locate-action";
pub const REPOSITORY_RECOVERY_REMOVE_SELECTOR: &str = "repository-recovery-remove-action";
pub const REPOSITORY_LOADING_SELECTOR: &str = "repository-loading";
pub const REPOSITORY_FAILED_SELECTOR: &str = "repository-failed";
const REF_ROW_PREFIX: &str = "ref-row-";

formatted_id!(ref_row_selector => ref_row_id(id: &str), "{REF_ROW_PREFIX}{id}");
formatted_id!(section_selector(prefix: &str, index: usize) -> String, "{prefix}-{index}");
formatted_id!(section_action_selector(prefix: &str, index: usize) -> String, "{prefix}-{index}-action");

pub const GRAPH_FIND_ID: &str = "graph-find";
pub const GRAPH_BRANCH_NAME_ID: &str = "graph-branch-name";
pub const FIND_BAR_SELECTOR: &str = "find-bar";
pub const FIND_PREVIOUS_ID: &str = "find-previous";
pub const FIND_NEXT_ID: &str = "find-next";
pub const FIND_CLOSE_ID: &str = "find-close";
pub const CENTRE_BAR_SELECTOR: &str = "centre-bar";
pub const STASH_PART_TRACKED_ID: &str = "stash-part-tracked";
pub const STASH_PART_UNTRACKED_ID: &str = "stash-part-untracked";
pub const STASH_PAGE_SELECTOR: &str = "stash-page";
pub const STASH_BASE_STRIP_SELECTOR: &str = "stash-base-strip";
pub const STASH_APPLY_ID: &str = "stash-page-apply";
pub const STASH_POP_ID: &str = "stash-page-pop";
pub const STASH_COPY_PATCH_ID: &str = "stash-page-copy-patch";
pub const STASH_ASK_DROP_ID: &str = "stash-page-drop";
pub const STASH_CONFIRM_DROP_ID: &str = "stash-page-drop-confirm";
pub const STASH_CANCEL_DROP_ID: &str = "stash-page-drop-cancel";
pub const STASH_SHOW_BASE_ID: &str = "stash-page-show-base";
pub const HISTORY_ACTIONS_ID: &str = "history-actions";
pub const HISTORY_COMPARE_ID: &str = "history-compare";
pub const HISTORY_COMPARE_FORM_MENU_ID: &str = "history-compare-form-menu";
pub const HISTORY_PURGE_MENU_ID: &str = "history-purge-menu";
pub const HISTORY_BISECT_MENU_ID: &str = "history-bisect-menu";
pub const COMPARE_OLD_INPUT_ID: &str = "compare-old-input";
pub const COMPARE_NEW_INPUT_ID: &str = "compare-new-input";
pub const COMPARE_PATH_INPUT_ID: &str = "compare-path-input";
pub const COMPARE_CLOSE_ID: &str = "compare-close";
pub const COMPARE_LOAD_ID: &str = "compare-load";
pub const COMPARE_FORM_SELECTOR: &str = "compare-form";
pub const GRAPH_LIST_ID: &str = "graph-list";
pub const GRAPH_LIST_SELECTOR: &str = "graph-list";
pub const GRAPH_MENU_ID: &str = "graph-ref-menu";
pub const GRAPH_MENU_SELECTOR: &str = "graph-ref-menu";
pub const GRAPH_EMPTY_SELECTOR: &str = "graph-empty";
pub const GRAPH_HEADER_SELECTOR: &str = "graph-column-header";
pub const GRAPH_INSIGHTS_TOGGLE_ID: &str = "graph-insights-toggle";
pub const GRAPH_INSIGHTS_CLEAR_ID: &str = "graph-insights-clear";
prefixed_id!(graph_heat_metric_id, GRAPH_HEAT_METRIC_PREFIX = "graph-heat-metric-", usize);

prefixed_id!(graph_insight_bin_id, GRAPH_INSIGHT_BIN_PREFIX = "graph-insight-bin-", usize);
const GRAPH_COLUMN_HANDLE_PREFIX: &str = "graph-column-handle-";

formatted_id!(graph_column_handle_selector => graph_column_handle_id(label: &str), "{GRAPH_COLUMN_HANDLE_PREFIX}{label}");

pub const COMMIT_SEARCH_SCOPE_ID: &str = "commit-search-scope";
pub const CODE_SEARCH_SCOPE_ID: &str = "code-search-scope";
pub const SEARCH_FIELD_CLEAR_ID_PREFIX: &str = "search-field-clear-";
pub const CODE_SEARCH_FILES_SCOPE_ID: &str = "code-search-files-scope";
pub const CODE_SEARCH_HITS_ID: &str = "code-search-hits";
pub const CODE_SEARCH_PANEL_SELECTOR: &str = "code-search-panel";
pub const CODE_SEARCH_STATUS_SELECTOR: &str = "code-search-status";
const CODE_SEARCH_HIT_PREFIX: &str = "code-search-hit-";

formatted_id!(code_search_hit_selector => code_search_hit_id(sha: &str), "{CODE_SEARCH_HIT_PREFIX}{sha}");
formatted_id!(code_line_hit_selector(position: usize) -> String, "{CODE_SEARCH_HIT_PREFIX}line-{position}");

const UNCOMMITTED_ROW_PREFIX: &str = "graph-uncommitted-row-";
const UNCOMMITTED_COUNTS_PREFIX: &str = "graph-uncommitted-counts-";
const UNCOMMITTED_NAME_PREFIX: &str = "graph-uncommitted-name-";
const UNCOMMITTED_BRANCH_PREFIX: &str = "graph-uncommitted-branch-";
const UNCOMMITTED_CURRENT_PREFIX: &str = "graph-uncommitted-current-";
const UNCOMMITTED_UNAVAILABLE_PREFIX: &str = "graph-uncommitted-unavailable-";
pub const GRAPH_ROW_ACCENT_BAR_SELECTOR: &str = "graph-row-accent-bar";
pub const GRAPH_ROW_CURSOR_RING_SELECTOR: &str = "graph-row-cursor-ring";
const UNCOMMITTED_COUNT_PREFIX: &str = "graph-uncommitted-count-";
const UNCOMMITTED_OPEN_PREFIX: &str = "graph-uncommitted-open-";
const COMMIT_ROW_PREFIX: &str = "commit-row-";
const COMMIT_OVERFLOW_PREFIX: &str = "commit-overflow-";
const COMMIT_REF_CHIP_PREFIX: &str = "commit-ref-chip-";
const GRAPH_REF_ROW_PREFIX: &str = "graph-ref-row-";
const GRAPH_REF_ACTION_PREFIX: &str = "graph-ref-action-";
const WORKTREE_OVERLAP_MARK_PREFIX: &str = "worktree-overlap-mark-";

formatted_id!(worktree_overlap_mark_selector => worktree_overlap_mark_id(path: &str), "{WORKTREE_OVERLAP_MARK_PREFIX}{path}");
pub const DETAIL_AGENT_MARK_ID: &str = "detail-agent-mark";
pub const DETAIL_EXPLAIN_ID: &str = "detail-explain";
prefixed_id!(commit_agent_mark_id, COMMIT_AGENT_MARK_PREFIX = "commit-agent-mark-", &str);
formatted_id!(uncommitted_row_selector => uncommitted_row_id(path: &str), "{UNCOMMITTED_ROW_PREFIX}{path}");
formatted_id!(uncommitted_counts_selector(path: &str) -> String, "{UNCOMMITTED_COUNTS_PREFIX}{path}");
formatted_id!(uncommitted_count_selector(path: &str, symbol: &str) -> String, "{UNCOMMITTED_COUNT_PREFIX}{symbol}-{path}");
formatted_id!(uncommitted_name_selector(path: &str) -> String, "{UNCOMMITTED_NAME_PREFIX}{path}");
formatted_id!(uncommitted_branch_selector(path: &str) -> String, "{UNCOMMITTED_BRANCH_PREFIX}{path}");
formatted_id!(uncommitted_unavailable_selector(path: &str) -> String, "{UNCOMMITTED_UNAVAILABLE_PREFIX}{path}");
formatted_id!(uncommitted_current_selector(path: &str) -> String, "{UNCOMMITTED_CURRENT_PREFIX}{path}");
formatted_id!(uncommitted_open_selector => uncommitted_open_id(path: &str), "{UNCOMMITTED_OPEN_PREFIX}{path}");
formatted_id!(commit_row_selector => commit_row_id(sha: &str), "{COMMIT_ROW_PREFIX}{sha}");
prefixed_id!(commit_issue_id, COMMIT_ISSUE_PREFIX = "commit-issue-", &str);
formatted_id!(commit_overflow_selector => commit_overflow_id(sha: &str), "{COMMIT_OVERFLOW_PREFIX}{sha}");
prefixed_id!(
    commit_worktree_marker_id,
    COMMIT_WORKTREE_MARKER_PREFIX = "commit-worktree-marker-",
    &str
);
formatted_id!(
    commit_bisect_mark_selector => commit_bisect_mark_id(sha: &str),
    "commit-bisect-mark-{sha}"
);
formatted_id!(graph_ref_row_selector => graph_ref_row_id(full_name: &str), "{GRAPH_REF_ROW_PREFIX}{full_name}");
formatted_id!(graph_ref_action_selector => graph_ref_action_id(full_name: &str), "{GRAPH_REF_ACTION_PREFIX}{full_name}");
formatted_id!(commit_ref_chip_id(sha: &str, ref_id: &str) -> SharedString, "{COMMIT_REF_CHIP_PREFIX}{sha}-{ref_id}");
formatted_id!(commit_ref_chip_selector(sha: &str) -> String, "{COMMIT_REF_CHIP_PREFIX}{sha}");
pub const DIFF_BLOCK_ID: &str = "diff-block";
pub const DIFF_LIST_ID: &str = "diff-list";
pub const DIFF_LIST_SELECTOR: &str = "diff-list";
pub const DIFF_EMPTY_SELECTOR: &str = "diff-empty";
pub const DIFF_LAYOUT_UNIFIED_ID: &str = "diff-layout-unified";
pub const DIFF_LAYOUT_SPLIT_ID: &str = "diff-layout-split";
pub const DIFF_HEADER_SELECTOR: &str = "diff-header";
pub const DIFF_PINNED_SELECTOR: &str = "diff-pinned";
pub const DIFF_HUNK_SELECTOR: &str = "diff-hunk";
pub const DIFF_GUTTER_SELECTOR: &str = "diff-gutter";
pub const DIFF_MARKER_SELECTOR: &str = "diff-marker";
pub const DIFF_TOKEN_TEXT_ID: &str = "diff-dependency-token-text";
pub const DEPENDENCY_CARD_SELECTOR: &str = "dependency-token-card";
pub const DIFF_LESS_ALL_ID: &str = "diff-less-context";
pub const DIFF_FOLD_ALL_ID: &str = "diff-fold-all";
pub const DIFF_PREVIOUS_HUNK_ID: &str = "diff-previous-hunk";
pub const DIFF_NEXT_HUNK_ID: &str = "diff-next-hunk";
pub const DETAIL_LIST_ID: &str = "detail-list";
pub const DETAIL_SCROLL_ID: &str = "detail-scroll";
pub const DETAIL_LIST_SELECTOR: &str = "detail-list";
pub const DETAIL_EMPTY_SELECTOR: &str = "detail-empty";
pub const DETAIL_HEADER_SELECTOR: &str = "detail-header";
pub const DETAIL_ISSUE_TEXT_ID: &str = "detail-issue-text";
pub const DETAIL_COMMIT_ROW_SELECTOR: &str = "detail-commit-row";
pub const DETAIL_PARENT_ROW_SELECTOR: &str = "detail-parent-row";
pub const DETAIL_ROOT_NOTE_SELECTOR: &str = "detail-root-note";
pub const DETAIL_MERGE_NOTE_SELECTOR: &str = "detail-merge-note";
pub const DETAIL_MISSING_SHA_SELECTOR: &str = "detail-missing-sha";
pub const DETAIL_IDENTITY_SELECTOR: &str = "detail-identity";
pub const DETAIL_BODY_ID: &str = "detail-body-markdown";
pub const DETAIL_BODY_SELECTOR: &str = "detail-body";
pub const DETAIL_FILES_EYEBROW_SELECTOR: &str = "detail-files-eyebrow";
pub const DETAIL_SUMMARY_SELECTOR: &str = "detail-summary";
pub const DETAIL_TOOLBAR_SELECTOR: &str = "detail-toolbar";
pub const CHANGED_FILE_STATUS_SELECTOR: &str = "changed-file-status";
pub const CHANGED_FILE_STATS_SELECTOR: &str = "changed-file-stats";
const DETAIL_HASH_REVEAL_PREFIX: &str = "detail-hash-reveal-";
const DETAIL_HASH_COPY_PREFIX: &str = "detail-hash-copy-";
const DETAIL_FILE_PREFIX: &str = "detail-file-";

formatted_id!(detail_file_selector => detail_file_id(index: usize), "{DETAIL_FILE_PREFIX}{index}");

pub const DETAIL_VIEW_TOGGLE_ID: &str = "detail-view-toggle";
const DETAIL_DIRECTORY_PREFIX: &str = "detail-directory-";

formatted_id!(detail_directory_selector => detail_directory_id(row: usize), "{DETAIL_DIRECTORY_PREFIX}{row}");

pub const INSPECTION_LIST_ID: &str = "inspection-list";
pub const INSPECTION_LIST_SELECTOR: &str = "inspection-list";
pub const BLAME_CARD_ID: &str = "blame-card";
pub const BLAME_CARD_SHOW_ID: &str = "blame-card-show";
pub const BLAME_CARD_COPY_SELECTOR: &str = "blame-card-copy";
pub const BLAME_CARD_BEFORE_ID: &str = "blame-card-before";

prefixed_id!(inspection_sha_id, INSPECTION_SHA_PREFIX = "inspection-sha-", usize);
prefixed_id!(inspection_explain_id, INSPECTION_EXPLAIN_PREFIX = "inspection-explain-", usize);
prefixed_id!(blame_cell_id, BLAME_CELL_PREFIX = "blame-cell-", usize);

pub const WORKING_LIST_ID: &str = "working-list";
pub const OWNERSHIP_PANEL_SELECTOR: &str = "ownership-gaps-panel";
pub const OWNERSHIP_LIST_ID: &str = "ownership-gaps-list";
pub const OWNERSHIP_NOTICE_SELECTOR: &str = "ownership-gaps-notice";
pub const WORKING_LIST_SELECTOR: &str = WORKING_LIST_ID;
pub const WORKING_TITLE_SELECTOR: &str = "working-title";
pub const WORKING_PANEL_SELECTOR: &str = "working-panel";
const WORKING_ROW_PREFIX: &str = "working-row-";
const WORKING_ACTION_PREFIX: &str = "working-action-";
pub const WORKING_FILTER_ID: &str = "working-filter";
const HUNK_STAGE_PREFIX: &str = "hunk-stage-";
const HUNK_UNSTAGE_PREFIX: &str = "hunk-unstage-";
const HUNK_CLEAR_PREFIX: &str = "hunk-clear-";
const HUNK_DISCARD_PREFIX: &str = "hunk-discard-";
const HUNK_REVERT_PREFIX: &str = "hunk-revert-";
const DIFF_LINE_PREFIX: &str = "diff-line-";
const DIFF_CONTEXT_PREFIX: &str = "diff-context-";
const DIFF_CONTEXT_UP: &str = "up";
const DIFF_CONTEXT_DOWN: &str = "down";
const DIFF_CONTEXT_LESS: &str = "less";
const DIFF_CONTEXT_WHOLE_LINE: &str = "whole";
const DIFF_CONTEXT_WHOLE_OLD_LINE: &str = "whole-old";
const DIFF_CONTEXT_FOLD: &str = "fold";
const DIFF_CONTEXT_FOLD_ALL: &str = "fold-all";
const DIFF_CONTEXT_TABLE: &str = "table";
const DIFF_CONTEXT_TABLE_ROWS: &str = "table-rows";
pub const DIFF_TABLE_ID: &str = "diff-view-table";
pub const DIFF_TEXT_ID: &str = "diff-view-text";
pub const DIFF_TABLE_NOTES_ID: &str = "diff-table-notes";
pub const DIFF_TABLE_SELECTOR: &str = "diff-table";

formatted_id!(working_row_selector => working_row_id(index: usize), "{WORKING_ROW_PREFIX}{index}");
formatted_id!(working_action_selector => working_action_id(index: usize), "{WORKING_ACTION_PREFIX}{index}");
formatted_id!(working_group_selector(group: &str) -> String, "{WORKING_GROUP_PREFIX}{group}");
prefixed_id!(working_group_id, WORKING_GROUP_PREFIX = "working-group-", &str);
prefixed_id!(working_bulk_id, WORKING_BULK_PREFIX = "working-bulk-", &str);
formatted_id!(hunk_stage_id(file: usize, hunk: usize) -> SharedString, "{HUNK_STAGE_PREFIX}{file}-{hunk}");
formatted_id!(hunk_unstage_id(file: usize, hunk: usize) -> SharedString, "{HUNK_UNSTAGE_PREFIX}{file}-{hunk}");
formatted_id!(hunk_clear_id(file: usize, hunk: usize) -> SharedString, "{HUNK_CLEAR_PREFIX}{file}-{hunk}");
formatted_id!(file_revert_id(file: usize) -> SharedString, "{HUNK_REVERT_PREFIX}{file}-file");
formatted_id!(hunk_revert_id(file: usize, hunk: usize) -> SharedString, "{HUNK_REVERT_PREFIX}{file}-{hunk}");
formatted_id!(hunk_discard_id(file: usize, hunk: usize) -> SharedString, "{HUNK_DISCARD_PREFIX}{file}-{hunk}");
formatted_id!(diff_line_selector => diff_line_id(anchor: LineAnchor), "{DIFF_LINE_PREFIX}{}-{}-{}", anchor.file, anchor.hunk, anchor.index);

pub fn diff_context_selector(intent: ContextIntent, file: usize, gap: usize) -> String {
    let kind = match intent {
        ContextIntent::Expand(ContextDirection::Up) => DIFF_CONTEXT_UP,
        ContextIntent::Expand(ContextDirection::Down) => DIFF_CONTEXT_DOWN,
        ContextIntent::Less => DIFF_CONTEXT_LESS,
        ContextIntent::Fold => DIFF_CONTEXT_FOLD,
        ContextIntent::FoldAll => DIFF_CONTEXT_FOLD_ALL,
        ContextIntent::WholeLine { old: true } => DIFF_CONTEXT_WHOLE_OLD_LINE,
        ContextIntent::WholeLine { old: false } => DIFF_CONTEXT_WHOLE_LINE,
        ContextIntent::ShowTable(_) => DIFF_CONTEXT_TABLE,
        ContextIntent::TableRows => DIFF_CONTEXT_TABLE_ROWS,
    };
    format!("{DIFF_CONTEXT_PREFIX}{kind}-{file}-{gap}")
}

pub fn diff_context_id(intent: ContextIntent, file: usize, gap: usize) -> SharedString {
    SharedString::from(diff_context_selector(intent, file, gap))
}

formatted_id!(diff_agent_marker_id(suggestion: &str) -> SharedString, "diff-agent-marker-{suggestion}");

pub const DIFF_TICKET_TEXT_ID: &str = "diff-ticket-text";

formatted_id!(diff_ticket_id(scope: impl Debug, old: Option<u32>, new: Option<u32>) -> SharedString, "diff-ticket-{scope:?}-{old:?}-{new:?}");

formatted_id!(table_cell_id(file: usize, row: Option<usize>, column: usize) -> SharedString, "diff-table-cell-{file}-{row:?}-{column}");

prefixed_id!(lfs_download_id, LFS_DOWNLOAD_PREFIX = "lfs-download-", &str);

pub const COMPOSER_SELECTOR: &str = "commit-composer";
pub const COMPOSER_SCROLL_ID: &str = "commit-composer-scroll";
pub const COMPOSER_SUMMARY_ID: &str = "composer-summary";
pub const COMPOSER_DESCRIPTION_ID: &str = "composer-description";
pub const COMPOSER_STEP_MESSAGE_ID: &str = "composer-step-message";
pub const COMPOSER_AUTHOR_NAME_ID: &str = "composer-author-name";
pub const COMPOSER_AUTHOR_EMAIL_ID: &str = "composer-author-email";
pub const COMPOSER_AUTHOR_TOGGLE_ID: &str = "composer-author-toggle";
pub const COMPOSER_AMEND_ID: &str = "composer-amend";
pub const COMPOSER_AMEND_WARNING_ID: &str = "composer-amend-warning";
pub const COMPOSER_COMMIT_ID: &str = "composer-commit";
pub const COMPOSER_RETARGET_ID: &str = "composer-amend-retarget";
pub const COMPOSER_SUGGESTION_ID: &str = "composer-suggestion";
pub const COMPOSER_OPTIONS_ID: &str = "composer-options";
pub const COMPOSER_PUSH_AFTER_ID: &str = "composer-push-after";
pub const COMPOSER_SKIP_HOOKS_ID: &str = "composer-skip-hooks";
pub const COMMIT_SUGGEST_ID: &str = "commit-suggest";
pub const COMMIT_SUGGEST_CANCEL_ID: &str = "commit-suggest-cancel";
pub const COMMIT_SUGGEST_AGAIN_ID: &str = "commit-suggest-again";
pub const COMMIT_SUGGEST_SHORTER_ID: &str = "commit-suggest-shorter";
pub const COMMIT_SUGGEST_MORE_DETAIL_ID: &str = "commit-suggest-more-detail";
pub const COMMIT_SUGGEST_BRING_BACK_ID: &str = "commit-suggest-bring-back";
pub const COMMIT_SUGGEST_OFFER_USE_ID: &str = "commit-suggest-offer-use";
pub const COMMIT_SUGGEST_OFFER_DISMISS_ID: &str = "commit-suggest-offer-dismiss";
pub const COMMIT_SUGGEST_NOTE_ID: &str = "commit-suggest-note";
pub const COMMIT_SUGGEST_REASON_ID: &str = "commit-suggest-reason";
pub const COMMIT_SUGGEST_OFF_SETTINGS_ID: &str = "commit-suggest-off-settings";
pub const AI_HELP_CONSENT_SELECTOR: &str = "ai-help-consent";
pub const AI_HELP_CONSENT_ALLOW_ID: &str = "ai-help-consent-allow";
pub const AI_HELP_CONSENT_NOT_NOW_ID: &str = "ai-help-consent-not-now";
pub const AI_HELP_CONSENT_FACTS_ID: &str = "ai-help-consent-facts";
pub const AI_HELP_CONSENT_FILE_ROW_ID: &str = "ai-help-consent-file-row";
pub const AI_HELP_CONSENT_FILE_LIST_ID: &str = "ai-help-consent-file-list";
pub const EXPLAIN_MODAL_SELECTOR: &str = "explain-modal";
pub const EXPLAIN_COPY_ID: &str = "explain-copy";
pub const EXPLAIN_ASK_AGAIN_ID: &str = "explain-ask-again";
pub const EXPLAIN_CLOSE_ID: &str = "explain-close";
pub const EXPLAIN_TARGET_ID: &str = "explain-target";
pub const EXPLAIN_FACTS_ID: &str = "explain-facts";
pub const EXPLAIN_ANSWER_ID: &str = "explain-answer";
pub const DISCARD_CONFIRM_SELECTOR: &str = "discard-confirmation";
pub const DISCARD_CONFIRM_ID: &str = "discard-confirm";
pub const DISCARD_CANCEL_ID: &str = "discard-cancel";

#[derive(Clone, Copy)]
pub struct ConfirmationIds {
    pub confirm_id: &'static str,
    pub cancel_id: &'static str,
    pub selector: &'static str,
}

pub const DISCARD_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: DISCARD_CONFIRM_ID,
    cancel_id: DISCARD_CANCEL_ID,
    selector: DISCARD_CONFIRM_SELECTOR,
};
pub const DISCARD_SAVE_REQUIRED_CONFIRM_SELECTOR: &str = "discard-save-required-confirmation";
pub const DISCARD_SAVE_REQUIRED_CONFIRM_ID: &str = "discard-save-required-confirm";
pub const DISCARD_SAVE_REQUIRED_CANCEL_ID: &str = "discard-save-required-cancel";
pub const DISCARD_SAVE_REQUIRED_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: DISCARD_SAVE_REQUIRED_CONFIRM_ID,
    cancel_id: DISCARD_SAVE_REQUIRED_CANCEL_ID,
    selector: DISCARD_SAVE_REQUIRED_CONFIRM_SELECTOR,
};
pub const DISCARDS_DELETE_CONFIRM_SELECTOR: &str = "discards-delete-confirmation";
pub const DISCARDS_DELETE_CONFIRM_ID: &str = "discards-delete-confirm";
pub const DISCARDS_DELETE_CANCEL_ID: &str = "discards-delete-cancel";
pub const DISCARDS_DELETE_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: DISCARDS_DELETE_CONFIRM_ID,
    cancel_id: DISCARDS_DELETE_CANCEL_ID,
    selector: DISCARDS_DELETE_CONFIRM_SELECTOR,
};
pub const LOCAL_REVIEW_MERGE_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: LOCAL_REVIEW_MERGE_CONFIRM_ID,
    cancel_id: LOCAL_REVIEW_MERGE_CANCEL_ID,
    selector: LOCAL_REVIEW_MERGE_CONFIRM_SELECTOR,
};
pub const REBASE_ABORT_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: REBASE_ABORT_CONFIRM_ID,
    cancel_id: REBASE_ABORT_CANCEL_ID,
    selector: REBASE_ABORT_CONFIRM_SELECTOR,
};
pub const SEQUENCE_ABORT_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: "sequence-abort-confirm",
    cancel_id: "sequence-abort-cancel",
    selector: "sequence-abort-confirmation",
};
pub const SESSION_ABORT_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: "session-abort-confirm",
    cancel_id: "session-abort-cancel",
    selector: "session-abort-confirmation",
};
pub const BISECT_STOP_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: "bisect-stop-confirm",
    cancel_id: "bisect-stop-cancel",
    selector: "bisect-stop-confirmation",
};
pub const BISECT_PREVIEW_SELECTOR: &str = "bisect-preview-modal";
pub const BISECT_RESULT_SELECTOR: &str = "bisect-result-modal";
pub const BISECT_GOOD_INPUT_ID: &str = "bisect-good-input";
pub const BISECT_BAD_INPUT_ID: &str = "bisect-bad-input";
pub const BISECT_PATHS_INPUT_ID: &str = "bisect-paths-input";
pub const BISECT_SWAP_ID: &str = "bisect-swap";
pub const BISECT_FIRST_PARENT_TOGGLE_ID: &str = "bisect-first-parent-toggle";
pub const BISECT_START_ID: &str = "bisect-start";
pub const BISECT_CANCEL_ID: &str = "bisect-cancel";
pub const BISECT_BAR_SELECTOR: &str = "bisect-bar";
pub const BISECT_GOOD_BUTTON_ID: &str = "bisect-bar-good";
pub const BISECT_BAD_BUTTON_ID: &str = "bisect-bar-bad";
pub const BISECT_SKIP_BUTTON_ID: &str = "bisect-bar-skip";
pub const BISECT_TAKE_BACK_BUTTON_ID: &str = "bisect-take-back";
pub const BISECT_OPEN_BUTTON_ID: &str = "bisect-bar-open";
pub const BISECT_VIEW_RESULT_BUTTON_ID: &str = "bisect-bar-view-result";
pub const BISECT_STOP_BUTTON_ID: &str = "bisect-bar-stop";
pub const BISECT_NEXT_BUTTON_ID: &str = "bisect-bar-next";
pub const BISECT_BAR_COMMIT_ID: &str = "bisect-bar-commit";
pub const BISECT_RESULT_CLOSE_ID: &str = "bisect-result-close";
pub const BISECT_RESULT_REVERT_ID: &str = "bisect-result-revert";
pub const BISECT_RESULT_OPEN_ID: &str = "bisect-result-open";
pub const BISECT_RESULT_COPY_ID: &str = "bisect-result-copy";
pub const BISECT_RESULT_STOP_ID: &str = "bisect-result-stop";
pub const BISECT_RESULT_PR_RETRY_ID: &str = "bisect-result-pr-retry";
pub const BISECT_REVERT_CONFIRM_ID: &str = "bisect-revert-confirm";
pub const BISECT_REVERT_CANCEL_ID: &str = "bisect-revert-cancel";
pub const BISECT_RESULT_TESTED_LIST_ID: &str = "bisect-result-tested-list";
pub const BISECT_RESULT_CANDIDATE_LIST_ID: &str = "bisect-result-candidate-list";
pub const BISECT_PREVIEW_INFO_SCROLL_ID: &str = "bisect-preview-info";
prefixed_id!(bisect_candidate_id, BISECT_CANDIDATE_PREFIX = "bisect-candidate-", &str);
pub const BISECT_AUTOMATIC_BUTTON_ID: &str = "bisect-bar-automatic";
pub const BISECT_RUN_SELECTOR: &str = "bisect-run-modal";
pub const BISECT_RUN_COMMAND_INPUT_ID: &str = "bisect-run-command-input";
pub const BISECT_RUN_TIMEOUT_INPUT_ID: &str = "bisect-run-timeout-input";
pub const BISECT_RUN_RUN_ID: &str = "bisect-run-run";
pub const BISECT_RUN_CANCEL_ID: &str = "bisect-run-cancel";
pub const BISECT_RUN_BACK_ID: &str = "bisect-run-back";
pub const BISECT_RUN_STOP_ID: &str = "bisect-run-stop";
pub const BISECT_RUN_CONFIRM_ID: &str = "bisect-run-confirm";
pub const BISECT_RUN_OUTPUT_SCROLL_ID: &str = "bisect-run-output";
pub const BISECT_RUN_ACCESS_HOST_ID: &str = "bisect-run-access-host";
pub const BISECT_RUN_ACCESS_MICRO_VM_ID: &str = "bisect-run-access-microvm";
pub const BISECT_RUN_ACCESS_NOT_ALLOWED_ID: &str = "bisect-run-access-not-allowed";

pub const DANGER_ZONE_SELECTOR: &str = "settings-danger-zone";
pub const DANGER_RESET_ID: &str = "settings-danger-reset";
pub const DANGER_RESET_CONFIRM_ID: &str = "settings-danger-confirm";
pub const DANGER_RESET_CANCEL_ID: &str = "settings-danger-cancel";
pub const DANGER_RESET_CONFIRM_SELECTOR: &str = "settings-danger-confirmation";
pub const DANGER_RESET_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: DANGER_RESET_CONFIRM_ID,
    cancel_id: DANGER_RESET_CANCEL_ID,
    selector: DANGER_RESET_CONFIRM_SELECTOR,
};

pub const COMMAND_PANEL_SELECTOR: &str = "command-panel";
pub const COMMAND_REMOTE_ID: &str = "command-remote";
pub const COMMAND_PRUNE_ID: &str = "command-prune";
pub const COMMAND_TAGS_ID: &str = "command-tags";
pub const COMMAND_NO_VERIFY_ID: &str = "command-no-verify";
pub const COMMAND_POLICY_ID: &str = "command-policy";
pub const COMMAND_SUBMIT_ID: &str = "command-submit";
pub const COMMAND_PUSH_UPSTREAM_ID: &str = "command-push-upstream";
pub const COMMAND_PUSH_NEW_ID: &str = "command-push-new";
pub const COMMAND_CANCEL_ID: &str = "command-cancel";
pub const COMMAND_CANCEL_PULL_ID: &str = "command-cancel-pull";
pub const COMMAND_RETRY_ID: &str = "command-retry";
const COMMAND_CHOICE_PREFIX: &str = "command-choice-";

prefixed_id!(command_run_id, COMMAND_RUN_PREFIX = "command-run-", &str);
formatted_id!(command_choice_id(group: &str, index: usize) -> SharedString, "{COMMAND_CHOICE_PREFIX}{group}-{index}");
prefixed_id!(command_options_id, COMMAND_OPTIONS_PREFIX = "command-options-", &str);

pub const REMOTE_HOST_SELECTOR: &str = "repository-remote-host";
pub const SLUG_REFRESH: &str = "refresh";
pub const SLUG_SETTINGS: &str = "settings";
pub const SLUG_COMMIT: &str = "commit";
pub const SLUG_BRANCH_MENU: &str = "branch-menu";
pub const SLUG_NETWORK_MENU: &str = "overflow";
pub const SLUG_MENU_NEW_BRANCH: &str = "new-branch";
pub const SLUG_MENU_COMPARE: &str = "compare-with-current";
const MENU_RUN_PREFIX: &str = "run-";
const MENU_OPTIONS_PREFIX: &str = "options-";

prefixed_id!(toolbar_action_id, TOOLBAR_ACTION_PREFIX = "repository-toolbar-", &str);
formatted_id!(menu_run_slug(kind_slug: &str) -> String, "{MENU_RUN_PREFIX}{kind_slug}");
formatted_id!(menu_options_slug(kind_slug: &str) -> String, "{MENU_OPTIONS_PREFIX}{kind_slug}");
prefixed_id!(toolbar_menu_item_id, TOOLBAR_MENU_ITEM_PREFIX = "repository-toolbar-menu-", &str);

pub const OPERATIONS_BAR_SELECTOR: &str = "operations-bar";
pub const STATE_LABEL_ID: &str = "stopped-label";
pub const STATE_MENU_ID: &str = "stopped-menu";
pub const INTEGRATION_BODY_ID: &str = "integration-body";
pub const INTEGRATION_DIALOG_SELECTOR: &str = "integration-dialog";
pub const INTEGRATION_CONFIRM_ID: &str = "integration-confirm";
pub const INTEGRATION_CANCEL_ID: &str = "integration-cancel";
pub const SESSIONS_PANEL_SELECTOR: &str = "recovered-sessions";
pub const RECOVERIES_PANEL_SELECTOR: &str = "paused-rebases";
pub const CONFLICTS_PANEL_SELECTOR: &str = "conflicts-panel";
pub const CONFLICTS_SUBMIT_ID: &str = "conflicts-submit";
pub const CONFLICTS_CLOSE_ID: &str = "conflicts-close";
pub const CONFLICTS_EMPTY_SELECTOR: &str = "conflicts-empty";
pub const OPERATION_INTEGRATE_SLUG: &str = "integrate";
pub const OPERATION_MERGE_SLUG: &str = "merge";
pub const OPERATION_MERGE_FAST_FORWARD_ONLY_SLUG: &str = "merge-ff-only";
pub const OPERATION_CHERRY_PICK_SLUG: &str = "cherry-pick";
pub const OPERATION_REBASE_SLUG: &str = "rebase";
pub const OPERATION_CONFLICTS_SLUG: &str = "conflicts";
pub const OPERATION_CONTINUE_SLUG: &str = "continue";
pub const OPERATION_SKIP_SLUG: &str = "skip";
pub const OPERATION_FORGET_SLUG: &str = "forget";
pub const OPERATION_ABORT_SLUG: &str = "abort";
pub const CONFLICT_PANE_OURS_SLUG: &str = "ours";
pub const CONFLICT_PANE_RESULT_SLUG: &str = "result";
pub const CONFLICT_PANE_THEIRS_SLUG: &str = "theirs";
pub const CONFLICT_OURS_ID: &str = "conflict-ours";
pub const CONFLICT_THEIRS_ID: &str = "conflict-theirs";
pub const CONFLICT_WHOLE_OURS_ID: &str = "conflict-whole-ours";
pub const CONFLICT_WHOLE_THEIRS_ID: &str = "conflict-whole-theirs";
pub const CONFLICT_ANCESTOR_TOGGLE_ID: &str = "conflict-ancestor-toggle";
pub const CONFLICT_PREVIOUS_HUNK_ID: &str = "conflict-previous-hunk";
pub const CONFLICT_NEXT_HUNK_ID: &str = "conflict-next-hunk";
pub const CONFLICT_HUNK_LIST_ID: &str = "conflict-hunk-list";
pub const CONFLICT_CASE_SELECTOR: &str = "conflict-case";
pub const CONFLICT_PANE_ANCESTOR_SLUG: &str = "ancestor";
pub const CONFLICT_RESULT_EDITOR_ID: &str = "conflict-result-editor";
pub const CONFLICT_PANE_BOTH_OURS_SLUG: &str = "both-ours";
pub const CONFLICT_PANE_BOTH_THEIRS_SLUG: &str = "both-theirs";
pub const CONFLICT_PANE_NEITHER_SLUG: &str = "neither";
pub const CONFLICT_OVERVIEW_SELECTOR: &str = "conflict-overview";
pub const CONFLICT_OVERVIEW_LIST_ID: &str = "conflict-overview-list";
pub const CONFLICT_LINE_PICKER_ID: &str = "conflict-line-picker";
pub const CONFLICT_LINE_PICKER_SECTION_SELECTOR: &str = "conflict-line-picker-section";
pub const CONFLICT_UNDO_ID: &str = "conflict-undo";
pub const CONFLICT_REDO_ID: &str = "conflict-redo";
pub const CONFLICT_NEXT_OPEN_ID: &str = "conflict-next-open";
pub const CONFLICTS_LEAVE_MODAL_SELECTOR: &str = "conflicts-leave-modal";
const CONFLICT_OVERVIEW_PREFIX: &str = "conflict-overview-";
const CONFLICT_HUNK_LINE_INFIX: &str = "-line-";
pub const REBASE_PANEL_SELECTOR: &str = "rebase-panel";
pub const REBASE_MODAL_SELECTOR: &str = "rebase-modal";
pub const REBASE_APPLY_ID: &str = "rebase-apply";
pub const REBASE_CANCEL_ID: &str = "rebase-cancel";
pub const REBASE_PREVIEW_SELECTOR: &str = "rebase-preview";
pub const REBASE_REPLACEMENT_SELECTOR: &str = "rebase-replacement";
pub const REBASE_KEEP_ID: &str = "rebase-keep-draft";
pub const REBASE_REPLACE_ID: &str = "rebase-replace-draft";
pub const REBASE_PREVIOUS_ID: &str = "rebase-steps-previous";
pub const REBASE_NEXT_ID: &str = "rebase-steps-next";
pub const REBASE_UPSTREAM_ID: &str = "rebase-upstream";
pub const REBASE_HEAD_ID: &str = "rebase-head";
pub const REBASE_BUILD_ID: &str = "rebase-build";
pub const REBASE_ABORT_CONFIRM_SELECTOR: &str = "rebase-abort-confirmation";
pub const REBASE_ABORT_CONFIRM_ID: &str = "rebase-abort-confirm";
pub const REBASE_ABORT_CANCEL_ID: &str = "rebase-abort-cancel";
pub const INTEGRATION_MORE_ID: &str = "integration-more-commits";
pub const INTEGRATION_COMMITS_ID: &str = "integration-moved-commits";
const ACCOUNT_CHOICE_INFIX: &str = "-choice-";
const CONFLICT_HUNK_PREFIX: &str = "conflict-hunk-";
const CONFLICT_PICK_LINES_PREFIX: &str = "conflict-pick-lines-";
const REBASE_ACTION_ITEM_PREFIX: &str = "rebase-action-item-";

prefixed_id!(operation_button_id, OPERATION_BUTTON_PREFIX = "operation-", &str);
prefixed_id!(integration_choice_id, INTEGRATION_CHOICE_PREFIX = "integration-choice-", &str);
prefixed_id!(recovery_continue_id, RECOVERY_CONTINUE_PREFIX = "recovery-continue-", usize);
prefixed_id!(recovery_abort_id, RECOVERY_ABORT_PREFIX = "recovery-abort-", usize);
prefixed_id!(recovery_close_id, RECOVERY_CLOSE_PREFIX = "recovery-close-", usize);
prefixed_id!(session_resume_id, SESSION_RESUME_PREFIX = "session-resume-", usize);
prefixed_id!(session_abort_id, SESSION_ABORT_PREFIX = "session-abort-", usize);
prefixed_id!(conflict_file_id, CONFLICT_FILE_PREFIX = "conflict-file-", usize);
formatted_id!(conflict_hunk_id(index: usize, slug: &str) -> SharedString, "{CONFLICT_HUNK_PREFIX}{index}-{slug}");
formatted_id!(conflict_pick_lines_selector(side: &str) -> String, "{CONFLICT_PICK_LINES_PREFIX}{side}");
formatted_id!(conflict_hunk_line_id(hunk: usize, slug: &str, line: usize) -> SharedString, "{CONFLICT_HUNK_PREFIX}{hunk}-{slug}{CONFLICT_HUNK_LINE_INFIX}{line}");
prefixed_id!(conflict_overview_tick_id, CONFLICT_OVERVIEW_PREFIX, usize);
prefixed_id!(conflict_pane_id, CONFLICT_PANE_PREFIX = "conflict-pane-", &str);
prefixed_id!(rebase_step_id, REBASE_STEP_PREFIX = "rebase-step-", usize);
prefixed_id!(rebase_row_id, REBASE_ROW_PREFIX = "rebase-row-", usize);
prefixed_id!(rebase_message_id, REBASE_MESSAGE_PREFIX = "rebase-message-", usize);
formatted_id!(rebase_action_item_id(index: usize, action: RebaseAction) -> SharedString, "{REBASE_ACTION_ITEM_PREFIX}{index}-{}", action.keyword());
prefixed_id!(rebase_up_id, REBASE_UP_PREFIX = "rebase-up-", usize);
prefixed_id!(rebase_down_id, REBASE_DOWN_PREFIX = "rebase-down-", usize);

pub const SETTINGS_VIEW_SELECTOR: &str = "settings-view";
pub const SETTINGS_TREE_SELECTOR: &str = "settings-tree";
pub const SETTINGS_NAV_LIST_ID: &str = "settings-nav-list";
pub const SETTINGS_PAGE_SELECTOR: &str = "settings-page";
pub const SETTINGS_PAGE_HEADER_SELECTOR: &str = "settings-page-header";
pub const SETTINGS_SEARCH_ID: &str = "settings-search";
pub const SETTINGS_PAGE_ID: &str = "settings-page-scroll";
pub const SETTINGS_OPEN_FILE_ID: &str = "settings-open-file";
pub const SETTINGS_CLOSE_ID: &str = "settings-close";
pub const SETTINGS_MANAGED_RETRY_ID: &str = "settings-managed-retry";
pub const APPEARANCE_PREVIEW_SELECTOR: &str = "settings-appearance-preview";
pub const SETTINGS_EMPTY_SELECTOR: &str = "settings-empty";
pub const SETTINGS_UNAVAILABLE_SELECTOR: &str = "settings-unavailable";
pub const RAIL_SETTINGS_ID: &str = "rail-settings";
pub const RAIL_FEEDBACK_ID: &str = "rail-feedback";
pub const FEEDBACK_DIALOG_SELECTOR: &str = "feedback-dialog";
pub const FEEDBACK_ANONYMOUS_ID: &str = "feedback-anonymous";
pub const FEEDBACK_EMAIL_ID: &str = "feedback-email";
pub const FEEDBACK_SUMMARY_ID: &str = "feedback-summary";
pub const FEEDBACK_DESCRIPTION_ID: &str = "feedback-description";
pub const FEEDBACK_KIND_ID_PREFIX: &str = "feedback-kind";
pub const FEEDBACK_RELOAD_ID: &str = "feedback-reload";
pub const FEEDBACK_FORGET_EMAIL_ID: &str = "feedback-forget-email";
pub const FEEDBACK_IMAGES_ID: &str = "feedback-images";
pub const FEEDBACK_LOGS_ID: &str = "feedback-logs";
pub const FEEDBACK_LOG_LIST_ID: &str = "feedback-log-list";
pub const FEEDBACK_REMOVE_ID_PREFIX: &str = "feedback-remove";
pub const FEEDBACK_SEND_ID: &str = "feedback-send";
pub const FEEDBACK_CLOSE_ID: &str = "feedback-close";
pub const MANAGED_PAGE_SELECTOR: &str = "managed-page";
pub const ACCOUNT_CONNECT_SELECTOR: &str = "account-connect";
pub const MODAL_TITLE_BAR_ID: &str = "modal-title-bar";
pub const ACCOUNT_PAGE_ID: &str = "account-page";
pub const ACCOUNT_PAGE_CONTENT_ID: &str = "account-page-content";
pub const ACCOUNT_SIGN_IN_SELECTOR: &str = "account-sign-in";
pub const ACCOUNT_SIGN_IN_CODE_SELECTOR: &str = "account-sign-in-code";
pub const ACCOUNT_SIGN_IN_NOTE_SELECTOR: &str = "account-sign-in-note";
pub const ACCOUNT_OPEN_ID: &str = "account-open";
pub const ACCOUNT_OWN_SERVER_ID: &str = "account-own-server";
pub const ACCOUNT_SIGN_IN_GITHUB_ID: &str = "account-sign-in-github";
pub const ACCOUNT_SIGN_IN_GITLAB_ID: &str = "account-sign-in-gitlab";
pub const ACCOUNT_SIGN_IN_CANCEL_ID: &str = "account-sign-in-cancel";
pub const ACCOUNT_SIGN_IN_OPEN_ID: &str = "account-sign-in-open";
pub const ACCOUNT_SIGN_IN_COPY_ID: &str = "account-sign-in-copy";
pub const ACCOUNT_GITVANE_ROW_SELECTOR: &str = "account-gitvane";
pub const ACCOUNT_GITVANE_MODAL_BODY_ID: &str = "account-gitvane-modal-body";
pub const ACCOUNT_GITVANE_MODAL_SELECTOR: &str = "account-gitvane-modal";
pub const ACCOUNT_GITVANE_CODE_SELECTOR: &str = "account-gitvane-code";
pub const ACCOUNT_GITVANE_CONNECT_ID: &str = "account-gitvane-connect";
pub const ACCOUNT_GITVANE_DISCONNECT_ID: &str = "account-gitvane-disconnect";
pub const ACCOUNT_GITVANE_CANCEL_ID: &str = "account-gitvane-cancel";
pub const ACCOUNT_GITVANE_OPEN_ID: &str = "account-gitvane-open";
pub const ACCOUNT_GITVANE_COPY_ID: &str = "account-gitvane-copy";
pub const LAYER_BUILD_SELECTOR: &str = "layer-build";
pub const LAYER_SOURCE_ID: &str = "layer-source";
pub const LAYER_BUILD_ID: &str = "layer-build-submit";
pub const LAYER_NEW_ID: &str = "layer-new";
pub const LAYER_CANCEL_ID: &str = "layer-cancel";
pub const LAYER_DIALOG_SELECTOR: &str = "layer-dialog";
pub const LAYER_REFRESH_ID: &str = "layer-refresh";
pub const ACCOUNT_SCOPE_ID: &str = "account-scope";
pub const ACCOUNT_KIND_ID: &str = "account-kind";
pub const ACCOUNT_CONNECT_TRACKER_ID: &str = "account-connect-tracker";
pub const ACCOUNT_TRACKERS_EMPTY_SELECTOR: &str = "account-trackers-empty";
pub const ACCOUNT_DEPLOYMENT_ID: &str = "account-deployment";
pub const ACCOUNT_TOKEN_KIND_ID: &str = "account-token-kind";
pub const ACCOUNT_SUBMIT_ID: &str = "account-submit";
pub const ACCOUNT_CANCEL_ID: &str = "account-cancel";
pub const FORM_DIALOG_BODY_ID: &str = "form-dialog-body";
pub const ACCOUNT_BIND_PREFIXES_ID: &str = "account-bind-prefixes";
pub const ACCOUNT_CLEAR_PREFIXES_ID: &str = "account-clear-prefixes";
pub const ACCOUNT_REMOVE_REMAINING_ID: &str = "account-remove-remaining";
const MANAGED_ROW_PREFIX: &str = "managed-row-";
const MANAGED_ACTION_PREFIX: &str = "managed-action-";
const SETTINGS_SCOPE_PREFIX: &str = "settings-scope-";
const SETTINGS_SCOPE_GLOBAL_SLUG: &str = "global";
const SETTINGS_SCOPE_REPOSITORY_SLUG: &str = "repository";
const SETTING_ROW_PREFIX: &str = "setting-row-";
const SETTING_CONTROL_PREFIX: &str = "setting-control-";
pub const SETTING_CONTROL_TEXT: &str = "text";
pub const SETTING_CONTROL_SLIDER: &str = "slider";
pub const SETTING_CONTROL_ENABLE: &str = "enable";
pub const SETTING_CONTROL_OVERRIDE: &str = "override";
pub const SETTING_CONTROL_RULE_ADD: &str = "add-rule";
pub const SETTING_CONTROL_DECREASE: &str = "decrease";
pub const SETTING_CONTROL_INCREASE: &str = "increase";
pub const SETTING_CONTROL_SHORTCUT_RECORD: &str = "shortcut-record";
pub const SETTING_CONTROL_SHORTCUT_RESET: &str = "shortcut-reset";
pub const SETTING_CONTROL_SHORTCUT_CLEAR: &str = "shortcut-clear";
pub const SETTING_CONTROL_SHORTCUT_RESET_ALL: &str = "shortcut-reset-all";

prefixed_id!(settings_category_id, SETTINGS_CATEGORY_PREFIX = "settings-category-", &str);

pub fn settings_scope_id(scope: SettingScope) -> SharedString {
    let slug = match scope {
        SettingScope::Global => SETTINGS_SCOPE_GLOBAL_SLUG,
        SettingScope::Repository => SETTINGS_SCOPE_REPOSITORY_SLUG,
    };
    SharedString::from(format!("{SETTINGS_SCOPE_PREFIX}{slug}"))
}

formatted_id!(setting_row_selector(key: &str) -> String, "{SETTING_ROW_PREFIX}{key}");
formatted_id!(setting_control_id(key: &str, option: &str) -> SharedString, "{SETTING_CONTROL_PREFIX}{key}-{option}");
prefixed_id!(setting_reset_id, SETTING_RESET_PREFIX = "setting-reset-", &str);
pub const ISSUES_BUTTON_ID: &str = "issues-button";
pub const ISSUES_PANEL_SELECTOR: &str = "issues-panel";
pub const TRIAGE_QUEUE_EMPTY_SELECTOR: &str = "triage-queue-empty";
pub const TRIAGE_VIEW_EMPTY_SELECTOR: &str = "triage-view-empty";
pub const TRIAGE_ROWS_EMPTY_SELECTOR: &str = "triage-rows-empty";
pub const TRIAGE_INPUT_ID: &str = "triage-input";
pub const ISSUES_INPUT_ID: &str = "issues-input";
pub const ISSUES_PREFIX_INPUT_ID: &str = "issues-prefix-input";
pub const ISSUES_REFRESH_ID: &str = "issues-refresh";
pub const ISSUES_CONNECT_ID: &str = "issues-connect";
pub const ISSUES_LIST_ID: &str = "issues-list";
pub const ISSUES_ROWS_ID: &str = "issues-rows";
pub const ISSUE_DETAIL_SELECTOR: &str = "issue-detail";
pub const ISSUE_DETAIL_CLOSE_ID: &str = "issue-detail-close";
pub const ISSUE_DETAIL_MORE_ID: &str = "issue-detail-more";
pub const ISSUE_DETAIL_SCROLL_ID: &str = "issue-detail-scroll";
pub const ISSUE_DETAIL_BROWSER_ID: &str = "issue-detail-browser";
pub const ISSUE_DETAIL_OPEN_ID: &str = "issue-detail-open";
pub const ISSUE_DETAIL_BACK_ID: &str = "issue-detail-back";
pub const ISSUE_DETAIL_PARENT_ID: &str = "issue-detail-parent";
pub const ISSUE_DETAIL_START_ID: &str = "issue-detail-start";
pub const ISSUES_HEADINGS_SELECTOR: &str = "issues-headings";
pub const ISSUES_HINT_SELECTOR: &str = "issues-hint";
pub const ISSUE_MENU_SLUG: &str = "menu";
pub const ISSUE_ASSIGNEE_SLUG: &str = "assignee";
pub const ISSUE_STATUS_SLUG: &str = "status";
pub const ISSUE_STATUS_MENU_ID: &str = "issue-status-menu";
pub const ISSUE_STATUS_OPTION_ID: &str = "issue-status-option";
pub const ISSUE_UPDATED_SLUG: &str = "updated";
pub const ISSUE_CARD_SELECTOR: &str = "issue-card";
pub const ISSUE_CARD_OPEN_ID: &str = "issue-card-open";
pub const ISSUE_COMMENT_INPUT_ID: &str = "issue-comment-input";
pub const JIRA_PR_URL_INPUT_ID: &str = "jira-pr-url-input";
pub const JIRA_PR_TITLE_INPUT_ID: &str = "jira-pr-title-input";
pub const JIRA_TRANSITIONS_ID: &str = "jira-transitions";
pub const JIRA_APPLY_TRANSITION_ID: &str = "jira-apply-transition";
pub const JIRA_PREPARE_FLOW_ID: &str = "jira-prepare-flow";
pub const ISSUE_COMMENT_POST_ID: &str = "issue-comment-post";
pub const JIRA_LINK_PR_ID: &str = "jira-link-pr";
pub const ISSUES_NOTICE_SELECTOR: &str = "issues-notice";
pub const MANAGEMENT_PANEL_SELECTOR: &str = "management-panel";
pub const MANAGEMENT_INPUT_ID: &str = "management-input";
pub const MANAGEMENT_SUBMIT_ID: &str = "management-submit";
pub const MANAGEMENT_SECONDARY_ID: &str = "management-secondary";
pub const MANAGEMENT_CLOSE_ID: &str = "management-close";
pub const MANAGEMENT_CANCEL_ID: &str = "management-cancel";
pub const MANAGEMENT_DIALOG_SELECTOR: &str = "management-dialog";
pub const MANAGEMENT_REMOTE_ADD_ID: &str = "management-remote-add";
pub const MANAGEMENT_PAGE_SCROLL_ID: &str = "management-page-scroll";
pub const MANAGEMENT_REFRESH_ID: &str = "management-refresh";
pub const MANAGEMENT_SUBTREE_FORM_ID: &str = "management-subtree-form";
pub const MANAGEMENT_SUBMODULE_ADD_ID: &str = "management-submodule-add";
pub const SUBMODULE_FORM_SELECTOR: &str = "submodule-form";
pub const SUBMODULE_FORM_ADDRESS_ID: &str = "submodule-form-address";
pub const SUBMODULE_FORM_FOLDER_ID: &str = "submodule-form-folder";
pub const SUBMODULE_FORM_BRANCH_ID: &str = "submodule-form-branch";
pub const SUBMODULE_FORM_SUBMIT_ID: &str = "submodule-form-submit";
pub const SUBMODULE_FORM_CANCEL_ID: &str = "submodule-form-cancel";
pub const MANAGEMENT_SUBTREES_INCOMPLETE_ID: &str = "management-subtrees-incomplete";
pub const SUBMODULE_MODAL_SELECTOR: &str = "submodule-modal";
pub const SUBMODULE_MODAL_EMPTY_SELECTOR: &str = "submodule-modal-empty";
pub const SUBMODULE_MODAL_CLOSE_ID: &str = "submodule-modal-close";
pub const SUBMODULE_MODAL_FIND_ID: &str = "submodule-modal-find";
pub const SUBMODULE_MODAL_LIST_ID: &str = "submodule-modal-list";
pub const SUBMODULE_MODAL_MORE_ID: &str = "submodule-modal-more";
pub const SUBMODULE_MODAL_CHECKOUT_ID: &str = "submodule-modal-checkout";
prefixed_id!(submodule_modal_copy_id, SUBMODULE_MODAL_COPY_PREFIX = "submodule-modal-copy-", usize);
prefixed_id!(
    submodule_modal_action_id,
    SUBMODULE_MODAL_ACTION_PREFIX = "submodule-modal-action-",
    &str
);
prefixed_id!(submodule_modal_row_id, SUBMODULE_MODAL_ROW_PREFIX = "submodule-modal-row-", usize);
pub const SWITCH_DIALOG_SELECTOR: &str = "switch-dialog";
pub const SWITCH_DIALOG_CANCEL_ID: &str = "switch-dialog-cancel";
pub const SWITCH_DIALOG_CARRY_ID: &str = "switch-dialog-carry";
pub const SWITCH_DIALOG_STASH_SWITCH_ID: &str = "switch-dialog-stash-switch";
pub const SWITCH_DIALOG_STASH_RETURN_ID: &str = "switch-dialog-stash-return";
pub const SWITCH_DIALOG_UNTRACKED_CHECKBOX_ID: &str = "switch-dialog-untracked-checkbox";
pub const SWITCH_DIALOG_NOTICE_ID: &str = "switch-dialog-notice";
pub const SWITCH_DIALOG_BODY_ID: &str = "switch-dialog-body";
const MANAGEMENT_NOTICE_PREFIX: &str = "management-notice-";
pub const MANAGEMENT_OPTION_ID: &str = "management-option";
pub const MANAGEMENT_HEALTH_BASE_ID: &str = "management-health-base";
pub const MANAGEMENT_HEALTH_HEADER_SELECTOR: &str = "management-health-header";
pub const REPO_SETTINGS_PANEL_SELECTOR: &str = "repo-settings-panel";
pub const REPO_SETTINGS_NOTICE_SELECTOR: &str = "repo-settings-notice";
pub const AUTHORIZE_GRANT_ID: &str = "repo-settings-authorize-grant";
pub const REPO_SETTINGS_CLOSE_ID: &str = "repo-settings-close";
pub const REPO_SETTINGS_SLUG_GENERAL: &str = "general";
pub const REPO_SETTINGS_SLUG_INTEGRATIONS: &str = "integrations";
pub const REPO_SETTINGS_SLUG_RULES: &str = "rules";
pub const REPO_SETTINGS_SLUG_ACCESS: &str = "access";
pub const REPO_SETTINGS_SLUG_AGENTS: &str = "agents";
pub const AGENT_ACCESS_SETTINGS_ID_NOT_ALLOWED: &str = "agent-access-settings-not-allowed";
pub const AGENT_ACCESS_DOCS_ID: &str = "agent-access-docs";
pub const AGENT_ACCESS_SETTINGS_ID_ON_THIS_COMPUTER: &str =
    "agent-access-settings-on-this-computer";
pub const AGENT_ACCESS_SETTINGS_ID_IN_MICRO_VM: &str = "agent-access-settings-in-microvm";
const REPO_SETTINGS_ROW_PREFIX: &str = "repo-settings-row-";
formatted_id!(agent_tool_group_id(group: &str) -> String, "agent-tools-{group}");
formatted_id!(rule_entry_id(rule: &str, part: &str) -> String, "repository-rule-{rule}-{part}");
formatted_id!(skill_entry_id(skill: &str, part: &str) -> String, "repository-skill-{skill}-{part}");
formatted_id!(server_entry_id(server: &str, part: &str) -> String, "repository-server-{server}-{part}");
formatted_id!(agent_tool_permission_id(group: &str, permission: &str) -> SharedString, "agent-tools-{group}-{permission}");
prefixed_id!(repo_settings_tab_id, REPO_SETTINGS_TAB_PREFIX = "repo-settings-tab-", &str);
formatted_id!(repo_settings_row_id(index: usize) -> String, "{REPO_SETTINGS_ROW_PREFIX}{index}");
formatted_id!(repo_settings_action_id(index: usize, slug: &str) -> SharedString, "{REPO_SETTINGS_ROW_PREFIX}{index}-{slug}");
pub const SLUG_WORKTREES: &str = "worktrees";
pub const SLUG_WORKTREE_CURRENT: &str = "worktree-current";
pub const SLUG_WORKTREE_CHANGES: &str = "worktree-changes";
pub const SLUG_WORKTREE_CLEAN: &str = "worktree-clean";
pub const SLUG_WORKTREE_LOCKED: &str = "worktree-locked";
pub const SLUG_WORKTREE_STALE: &str = "worktree-stale";
pub const WORKTREES_EMPTY_SELECTOR: &str = "worktrees-empty";
pub const WORKTREES_FIND_ID: &str = "worktrees-find";
pub const WORKTREES_PRUNE_ID: &str = "worktrees-prune";
pub const WORKTREES_NEW_ID: &str = "worktrees-new";
pub const WORKTREES_LIST_ID: &str = "worktrees-list";
pub const WORKTREES_CREATE_MODE_NEW_ID: &str = "worktrees-create-mode-new";
pub const WORKTREES_CREATE_MODE_EXISTING_ID: &str = "worktrees-create-mode-existing";
pub const WORKTREES_CREATE_BRANCH_ID: &str = "worktrees-create-branch";
pub const WORKTREES_CREATE_FROM_ID: &str = "worktrees-create-from";
pub const WORKTREES_CREATE_SUBMIT_ID: &str = "worktrees-create-submit";
pub const WORKTREES_CREATE_CANCEL_ID: &str = "worktrees-create-cancel";
pub const WORKTREES_CREATE_OPEN_ID: &str = "worktrees-create-open";
pub const WORKTREES_ROW_PREFIX: &str = "worktrees-row-";
pub const WORKTREE_CELL_PATH: &str = "path";
pub const WORKTREE_ACTION_OPEN: &str = "open";
pub const WORKTREE_ACTION_REVEAL: &str = "reveal";
pub const WORKTREE_ACTION_REMOVE: &str = "remove";
pub const WORKTREE_ACTION_FORCE: &str = "force";
pub const WORKTREE_ACTION_STOP_AGENT: &str = "stop-agent";
pub const WORKTREES_FILTER_ALL_ID: &str = "worktrees-filter-all";
formatted_id!(worktrees_filter_id(slug: &str) -> SharedString, "worktrees-filter-{slug}");
prefixed_id!(worktrees_row_id, WORKTREES_ROW_PREFIX, usize);
formatted_id!(worktrees_header_id(slug: &str) -> SharedString, "worktrees-header-{slug}");
formatted_id!(worktrees_action_id(index: usize, action: &str) -> SharedString, "{WORKTREES_ROW_PREFIX}{index}-{action}");
pub const DISCARDS_MODAL_SELECTOR: &str = "discards-modal";
pub const DISCARDS_EMPTY_SELECTOR: &str = "discards-empty";
pub const DISCARDS_LOADING_SELECTOR: &str = "discards-loading";
pub const DISCARDS_FAILED_SELECTOR: &str = "discards-failed";
pub const DISCARDS_CLOSE_ID: &str = "discards-close";
pub const CODE_NOTES_MODAL_SELECTOR: &str = "code-notes-modal";
pub const CODE_NOTES_EMPTY_SELECTOR: &str = "code-notes-empty";
pub const CODE_NOTES_CLOSE_ID: &str = "code-notes-close";
pub const CODE_NOTES_LIST_ID: &str = "code-notes-list";
pub const CODE_NOTES_FIELD_ID: &str = "code-notes-field";
pub const CODE_NOTES_ADD_ID: &str = "code-notes-add";
pub const CODE_NOTES_SAVE_ID: &str = "code-notes-save";
pub const CODE_NOTES_CANCEL_ID: &str = "code-notes-cancel";
pub const ISSUE_BRANCH_CURRENT_ID: &str = "issue-branch-current";
pub const ISSUE_BRANCH_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: "issue-branch-confirm",
    cancel_id: "issue-branch-cancel",
    selector: "issue-branch-confirmation",
};
pub const CODE_NOTES_REMOVE_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: "code-notes-remove-confirm",
    cancel_id: "code-notes-remove-cancel",
    selector: "code-notes-remove-confirmation",
};
pub const CODE_NOTES_DISCARD_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: "code-notes-discard-confirm",
    cancel_id: "code-notes-discard-cancel",
    selector: "code-notes-discard-confirmation",
};
formatted_id!(code_note_card_id(id: &str) -> SharedString, "code-note-{id}");
formatted_id!(code_note_edit_id(id: &str) -> SharedString, "code-note-edit-{id}");
formatted_id!(code_note_remove_id(id: &str) -> SharedString, "code-note-remove-{id}");
formatted_id!(diff_note_marker_id(file: usize, line: u32) -> SharedString, "diff-note-marker-{file}-{line}");
pub const DISCARDS_LIST_ID: &str = "discards-list";
pub const DISCARDS_ROW_PREFIX: &str = "discards-row-";
pub const DISCARD_ACTION_RESTORE: &str = "restore";
pub const DISCARD_ACTION_DELETE: &str = "delete";
pub const WORKING_DISCARDS_OPEN_ID: &str = "working-discards-open";
formatted_id!(discards_row_selector => discards_row_id(id: &str), "{DISCARDS_ROW_PREFIX}{id}");
formatted_id!(discards_action_id(id: &str, action: &str) -> SharedString, "{DISCARDS_ROW_PREFIX}{id}-{action}");
pub const SLUG_STASHES: &str = "stashes";
pub const SLUG_SUBMODULES: &str = "submodules";
pub const SLUG_SUBTREES: &str = "subtrees";
pub const SLUG_BRANCH_HEALTH: &str = "branch-health";
pub const SLUG_BRANCHES: &str = "branches";
pub const SLUG_REMOTES: &str = "remotes";
pub const SLUG_TEAM_DOCUMENTS: &str = "team-documents";
const ISSUE_ROW_PREFIX: &str = "issue-row-";
const MANAGEMENT_ROW_PREFIX: &str = "management-row-";
formatted_id!(issue_source_row_id(index: usize) -> String, "issue-source-{index}");
formatted_id!(issue_row_id(index: usize) -> String, "{ISSUE_ROW_PREFIX}{index}");
formatted_id!(issue_action_id(index: usize, slug: &str) -> SharedString, "{ISSUE_ROW_PREFIX}{index}-{slug}");
prefixed_id!(jira_transition_id, JIRA_TRANSITION_PREFIX = "jira-transition-", usize);
prefixed_id!(management_tab_id, MANAGEMENT_TAB_PREFIX = "management-tab-", &str);
formatted_id!(management_row_id(scope: &str, index: usize) -> String, "{MANAGEMENT_ROW_PREFIX}{scope}-{index}");
formatted_id!(management_notice_selector(scope: &str) -> String, "{MANAGEMENT_NOTICE_PREFIX}{scope}");
pub fn management_field_id(index: usize) -> String {
    if index == 0 {
        MANAGEMENT_INPUT_ID.to_owned()
    } else {
        format!("{MANAGEMENT_INPUT_ID}-{index}")
    }
}
formatted_id!(management_health_base_item_id(index: usize) -> SharedString, "{MANAGEMENT_HEALTH_BASE_ID}-item-{index}");
formatted_id!(management_action_id(index: usize, slug: &str) -> SharedString, "{MANAGEMENT_ROW_PREFIX}{index}-{slug}");
prefixed_id!(managed_page_id, MANAGED_PAGE_PREFIX = "managed-page-", &str);
formatted_id!(managed_row_selector(row: &str) -> String, "{MANAGED_ROW_PREFIX}{row}");

prefixed_id!(managed_menu_id, MANAGED_MENU_PREFIX = "managed-menu-", &str);

const SELECT_TRIGGER_SUFFIX: &str = "-trigger";

formatted_id!(select_trigger_selector(selector: &str) -> String, "{selector}{SELECT_TRIGGER_SUFFIX}");
formatted_id!(choice_id(menu: &str, index: usize) -> SharedString, "{menu}{ACCOUNT_CHOICE_INFIX}{index}");
formatted_id!(secret_save_button_id(field: &str) -> SharedString, "{field}-save");
prefixed_id!(account_field_id, ACCOUNT_FIELD_PREFIX = "account-field-", &str);
prefixed_id!(source_row_id, SOURCE_ROW_PREFIX = "source-row-", usize);
prefixed_id!(source_session_id, SOURCE_SESSION_PREFIX = "source-session-", usize);
prefixed_id!(source_target_id, SOURCE_TARGET_PREFIX = "source-target-", &str);
prefixed_id!(source_depth_id, SOURCE_DEPTH_PREFIX = "source-depth-", usize);
prefixed_id!(account_tab_id, ACCOUNT_TAB_PREFIX = "account-tab-", usize);
prefixed_id!(forge_account_id, FORGE_ACCOUNT_PREFIX = "forge-account-", usize);
prefixed_id!(forge_owner_id, FORGE_OWNER_PREFIX = "forge-owner-", usize);
prefixed_id!(forge_row_id, FORGE_ROW_PREFIX = "forge-row-", usize);
prefixed_id!(forge_row_clone_id, FORGE_ROW_CLONE_PREFIX = "forge-row-clone-", usize);
prefixed_id!(source_field_id, SOURCE_FIELD_PREFIX = "source-field-", &str);
prefixed_id!(issues_state_id, ISSUES_STATE_PREFIX = "issues-state-", usize);
prefixed_id!(issues_scope_id, ISSUES_SCOPE_PREFIX = "issues-scope-", usize);
prefixed_id!(issues_source_id, ISSUES_SOURCE_PREFIX = "issues-source-", usize);
prefixed_id!(issues_sort_id, ISSUES_SORT_PREFIX = "issues-sort-", usize);
prefixed_id!(repo_pr_state_id, REPO_PR_STATE_PREFIX = "repo-pr-state-", usize);
prefixed_id!(repo_pr_view_id, REPO_PR_VIEW_PREFIX = "repo-pr-view-", usize);
prefixed_id!(
    repo_pr_view_teams_unknown_id,
    REPO_PR_VIEW_TEAMS_UNKNOWN_PREFIX = "repo-pr-view-teams-unknown-",
    usize
);
prefixed_id!(repo_pr_view_remove_id, REPO_PR_VIEW_REMOVE_PREFIX = "repo-pr-view-remove-", usize);
prefixed_id!(
    repo_pr_query_suggestion_id,
    REPO_PR_QUERY_SUGGESTION_PREFIX = "repo-pr-query-suggestion-",
    usize
);
prefixed_id!(
    repo_pr_reviewer_suggestion_id,
    REPO_PR_REVIEWER_SUGGESTION_PREFIX = "repo-pr-reviewer-suggestion-",
    usize
);
prefixed_id!(repo_pr_conversation_comment_id, REPO_PR_CONVERSATION_COMMENT_PREFIX, usize);
prefixed_id!(repo_pr_facet_id, REPO_PR_FACET_PREFIX = "repo-pr-facet-", usize);
formatted_id!(repo_pr_facet_option_id(facet: usize, option: usize) -> SharedString, "{REPO_PR_FACET_PREFIX}{facet}-option-{option}");
prefixed_id!(local_pull_request_row_id, REPO_PR_LOCAL_ROW_PREFIX = "repo-pr-local-row-", usize);
prefixed_id!(local_review_field_id, LOCAL_REVIEW_FIELD_PREFIX = "local-review-field-", usize);
prefixed_id!(local_review_thread_id, LOCAL_REVIEW_THREAD_PREFIX = "local-review-thread-", usize);
prefixed_id!(local_review_resolve_id, LOCAL_REVIEW_RESOLVE_PREFIX = "local-review-resolve-", usize);
prefixed_id!(local_review_accept_id, LOCAL_REVIEW_ACCEPT_PREFIX = "local-review-accept-", usize);
prefixed_id!(local_review_reject_id, LOCAL_REVIEW_REJECT_PREFIX = "local-review-reject-", usize);
prefixed_id!(
    local_review_check_row_id,
    LOCAL_REVIEW_CHECK_ROW_PREFIX = "local-review-check-",
    usize
);
prefixed_id!(local_review_file_id, LOCAL_REVIEW_FILE_PREFIX = "local-review-file-", usize);
prefixed_id!(compare_file_id, COMPARE_FILE_PREFIX = "compare-file-", usize);
prefixed_id!(layer_field_id, LAYER_FIELD_PREFIX = "layer-field-", &str);
formatted_id!(managed_action_id(row: &str, label: &str) -> SharedString, "{MANAGED_ACTION_PREFIX}{row}-{label}");

pub const WORKER_PANEL_SELECTOR: &str = "remote-worker-panel";
pub const WORKER_EMPTY_SELECTOR: &str = "remote-worker-empty";
pub const WORKER_INPUT_ID: &str = "remote-worker-input";
pub const WORKER_LAUNCH_ID: &str = "remote-worker-launch-control";
pub const WORKER_LOGS_ID: &str = "remote-worker-logs-scroll";
pub const WORKER_LOGS_SELECTOR: &str = "remote-worker-logs";
pub const WORKER_PROFILE_SELECTOR: &str = "remote-worker-profile-control";
pub const WORKER_INPUT_SELECTOR: &str = "remote-worker-input-control";
pub const MODEL_TILE_CLAUDE_ID: &str = "model-tile-claude-code";
pub const MODEL_TILE_CODEX_ID: &str = "model-tile-codex";
pub const MODEL_TILE_ANTIGRAVITY_ID: &str = "model-tile-antigravity";
pub const MODEL_OFFER_IDS: [&str; 4] =
    [MODEL_TILE_CLAUDE_ID, MODEL_TILE_CODEX_ID, MODEL_TILE_ANTIGRAVITY_ID, MODEL_ADD_KEY_ID];
pub const MODEL_CAPACITY_ID: &str = "model-capacity";
pub const MODEL_ADD_ACCOUNT_ID: &str = "model-add-account";
pub const MODEL_FORM_ID: &str = "model-provider-form";
pub const SIGN_IN_DIALOG_ID: &str = "antigravity-sign-in";
pub const SIGN_IN_CODE_ID: &str = "antigravity-sign-in-code";
pub const SIGN_IN_REOPEN_ID: &str = "antigravity-sign-in-reopen";
pub const SIGN_IN_COPY_ID: &str = "antigravity-sign-in-copy";
pub const SIGN_IN_DEVICE_CANCEL_ID: &str = "antigravity-sign-in-device-cancel";
pub const SIGN_IN_DEVICE_CODE_SELECTOR: &str = "antigravity-sign-in-device-code";
pub const MODEL_THIS_COMPUTER_SUFFIX: &str = ":this-computer";
pub const MODEL_VIRTUAL_MACHINE_SUFFIX: &str = ":virtual-machine";
pub const AGENT_RUN_ADD_SIGN_IN_PREFIX: &str = "agent-run-add-sign-in-";
pub const SIGN_IN_SEND_ID: &str = "antigravity-sign-in-send";
pub const SIGN_IN_RESTART_ID: &str = "antigravity-sign-in-restart";
pub const SIGN_IN_CANCEL_ID: &str = "antigravity-sign-in-cancel";
pub const SIGN_IN_PLANS_ID: &str = "antigravity-sign-in-plans";
pub const SIGN_IN_PLAN_ID_PREFIX: &str = "antigravity-sign-in-plan-";
pub const MODEL_ADD_KEY_ID: &str = "model-add-key";
pub const MODEL_ADD_SUBMIT_ID: &str = "model-add-submit";
pub const MODEL_CANCEL_ID: &str = "model-form-cancel";
pub const MODEL_REMOVE_CONFIRM_ID: &str = "model-remove-confirm";
pub const MODEL_REMOVE_CANCEL_ID: &str = "model-remove-cancel";
pub const MODEL_REMOVE_CONFIRM_SELECTOR: &str = "model-remove-confirmation";
pub const MODEL_REMOVE_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: MODEL_REMOVE_CONFIRM_ID,
    cancel_id: MODEL_REMOVE_CANCEL_ID,
    selector: MODEL_REMOVE_CONFIRM_SELECTOR,
};
pub const MODEL_TERMS_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: "model-terms-confirm",
    cancel_id: "model-terms-cancel",
    selector: "model-terms-confirmation",
};
pub const MODEL_LANE_ID: &str = "model-add-lane";
pub const MODEL_CONCURRENCY_KEY: &str = "model-add-concurrency";
pub const AI_HELP_SERVICE_MENU_ID: &str = "ai-help-service";
pub const AI_HELP_ADDRESS_ID: &str = "ai-help-address";
pub const AI_HELP_FIND_ID: &str = "ai-help-find";
pub const AI_HELP_ACCOUNT_MENU_ID: &str = "ai-help-account";
pub const AI_HELP_ASSIGNMENT_MENU_ID: &str = "ai-help-assignment";
pub const AI_HELP_SHARED_MODEL_MENU_ID: &str = "ai-help-shared-model-menu";
pub const AI_HELP_MESSAGE_MODEL_MENU_ID: &str = "ai-help-message-model-menu";
pub const AI_HELP_EXPLAIN_MODEL_MENU_ID: &str = "ai-help-explain-model-menu";
pub const AI_HELP_SPLIT_MODEL_MENU_ID: &str = "ai-help-split-model-menu";
pub const AI_HELP_SHARED_MODEL_ID: &str = "ai-help-shared-model";
pub const AI_HELP_MESSAGE_MODEL_ID: &str = "ai-help-message-model";
pub const AI_HELP_EXPLAIN_MODEL_ID: &str = "ai-help-explain-model";
pub const AI_HELP_SPLIT_MODEL_ID: &str = "ai-help-split-model";
pub const AI_HELP_TEST_ID: &str = "ai-help-test";
pub const AI_HELP_SAVE_ID: &str = "ai-help-save";
pub const AI_HELP_ACCOUNTS_LINK_ID: &str = "ai-help-accounts-link";
formatted_id!(ai_help_consent_revoke_id(id: &str) -> SharedString, "ai-help-consent-{id}");
formatted_id!(ai_help_consent_row_id(id: &str) -> SharedString, "ai-help-choice-{id}");
formatted_id!(signing_effective_row_id(key: &str) -> SharedString, "signing-effective-{key}");
pub const AI_HELP_TEST_ROW_SELECTOR: &str = "ai-help-test-row";
formatted_id!(kept_worktree_row_id(run: &str) -> SharedString, "kept-worktree-{run}");
formatted_id!(setting_entry_row_id(id: &str) -> SharedString, "setting-entry-{id}");

prefixed_id!(model_field_id, MODEL_FIELD_PREFIX = "model-field-", &str);

pub const CONTEXT_MENU_ID: &str = "context-menu";
pub const CONTEXT_MENU_SELECTOR: &str = "context-menu";
pub const CONTEXT_PROMPT_ID: &str = "context-menu-prompt";
pub const CONTEXT_PROMPT_SELECTOR: &str = "context-menu-prompt";
pub const CONTEXT_PROMPT_SUBMIT_ID: &str = "context-menu-submit";
pub const CONTEXT_PROMPT_CANCEL_ID: &str = "context-menu-cancel";
pub const CONTEXT_CONFIRM_SELECTOR: &str = "context-menu-confirmation";
pub const CONTEXT_CONFIRM_ID: &str = "context-menu-confirm";
pub const CONTEXT_CONFIRM_CANCEL_ID: &str = "context-menu-confirm-cancel";
pub const CONTEXT_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: CONTEXT_CONFIRM_ID,
    cancel_id: CONTEXT_CONFIRM_CANCEL_ID,
    selector: CONTEXT_CONFIRM_SELECTOR,
};
pub const CONTEXT_SLUG_CHECKOUT: &str = "checkout";
pub const CONTEXT_SLUG_CHECKOUT_COMMIT: &str = "checkout-commit";
pub const CONTEXT_SLUG_MERGE: &str = "merge";
pub const CONTEXT_SLUG_MERGE_FAST_FORWARD_ONLY: &str = "merge-ff-only";
pub const CONTEXT_SLUG_REBASE: &str = "rebase";
pub const CONTEXT_SLUG_RENAME: &str = "rename";
pub const CONTEXT_SLUG_DELETE: &str = "delete";
pub const CONTEXT_SLUG_DELETE_REMOTE: &str = "delete-remote";
pub const CONTEXT_SLUG_EXPAND_ALL_FOLDERS: &str = "expand-all-folders";
pub const CONTEXT_SLUG_COLLAPSE_ALL_FOLDERS: &str = "collapse-all-folders";
pub const CONTEXT_SLUG_COPY_FOLDER_PREFIX: &str = "copy-folder-prefix";
pub const CONTEXT_SLUG_DELETE_FOLDER_BRANCHES: &str = "delete-folder-branches";
pub const CONTEXT_SLUG_DELETE_FOLDER_REMOTE_BRANCHES: &str = "delete-folder-remote-branches";
pub const CONTEXT_SLUG_DELETE_TAG: &str = "delete-tag";
pub const CONTEXT_SLUG_SET_UPSTREAM: &str = "set-upstream";
pub const CONTEXT_SLUG_PUSH: &str = "push";
pub const CONTEXT_SLUG_PUSH_TAG: &str = "push-tag";
pub const CONTEXT_SLUG_PULL: &str = "pull";
pub const CONTEXT_SLUG_CREATE_TAG: &str = "create-tag";
pub const CONTEXT_SLUG_CREATE_BRANCH: &str = "create-branch";
pub const CONTEXT_SLUG_COPY_NAME: &str = "copy-name";
pub const CONTEXT_SLUG_COPY_SHA: &str = "copy-sha";
pub const CONTEXT_SLUG_REVERT: &str = "revert";
pub const CONTEXT_SLUG_RESET_CURRENT: &str = "reset-current";
pub const CONTEXT_SLUG_RESET_SOFT: &str = "reset-soft";
pub const CONTEXT_SLUG_RESET_MIXED: &str = "reset-mixed";
pub const CONTEXT_SLUG_RESET_HARD: &str = "reset-hard";
pub const CONTEXT_SLUG_CREATE_WORKTREE: &str = "create-worktree";
pub const CONTEXT_SLUG_CREATE_ANNOTATED_TAG: &str = "create-annotated-tag";
pub const CONTEXT_SLUG_EDIT_MESSAGE: &str = "edit-message";
pub const CONTEXT_SLUG_DROP_COMMIT: &str = "drop-commit";
pub const CONTEXT_SLUG_MOVE_DOWN: &str = "move-down";
pub const CONTEXT_SLUG_MOVE_UP: &str = "move-up";
pub const CONTEXT_SLUG_APPLY_STASH: &str = "apply-stash";
pub const CONTEXT_SLUG_POP_STASH: &str = "pop-stash";
pub const CONTEXT_SLUG_DROP_STASH: &str = "drop-stash";
pub const CONTEXT_SLUG_OPEN_DIFF: &str = "open-diff";
pub const CONTEXT_SLUG_OPEN_ISSUE: &str = "open-issue";
pub const CONTEXT_SLUG_START_WORK: &str = "start-work";
pub const CONTEXT_SLUG_COPY_KEY: &str = "copy-key";
pub const CONTEXT_SLUG_SELECT_COMMIT: &str = "select-commit";
pub const CONTEXT_SLUG_CI_RUNS: &str = "ci-runs";
pub const CONTEXT_SLUG_BISECT: &str = "bisect";
pub const CONTEXT_SLUG_EXPLAIN: &str = "explain";
pub const CONTEXT_SLUG_CHERRY_PICK: &str = "cherry-pick";
pub const CONTEXT_SLUG_REBASE_FROM_HERE: &str = "rebase-from-here";
pub const CONTEXT_SLUG_COMPARE_WORKDIR: &str = "compare-workdir";
pub const CONTEXT_SLUG_PIN_TO_LEFT: &str = "pin-to-left";
pub const CONTEXT_SLUG_UNPIN_FROM_LEFT: &str = "unpin-from-left";
pub const CONTEXT_SLUG_HIDE_REF: &str = "hide-ref";
pub const CONTEXT_SLUG_SHOW_REF: &str = "show-ref";
pub const CONTEXT_SLUG_SOLO_REF: &str = "solo-ref";
pub const CONTEXT_SLUG_UNSOLO_REF: &str = "unsolo-ref";
pub const CONTEXT_SLUG_APPLY_PATCH: &str = "apply-patch";
pub const CONTEXT_SLUG_PASTE_PATCH: &str = "paste-patch";
pub const CONTEXT_SLUG_START_PULL_REQUEST: &str = "start-pull-request";
pub const CONTEXT_SLUG_VIEW_PULL_REQUEST: &str = "view-pull-request";
pub const CONTEXT_SLUG_VIEW_PULL_REQUEST_CHANGES: &str = "view-pull-request-changes";
pub const CONTEXT_SLUG_OPEN_PULL_REQUEST_IN_BROWSER: &str = "open-pull-request-in-browser";
pub const CONTEXT_SLUG_CREATE_PATCH: &str = "create-patch";
pub const CONTEXT_SLUG_COPY_PATH: &str = "copy-path";
pub const CONTEXT_SLUG_OPEN_DEFAULT: &str = "open-default";
pub const CONTEXT_SLUG_REVEAL_FILE: &str = "reveal-file";
pub const CONTEXT_SLUG_PURGE_HISTORY: &str = "purge-history";
pub const CONTEXT_SLUG_ADD_NOTE: &str = "add-note";
pub const CONTEXT_SLUG_FILE_NOTES: &str = "file-notes";
pub const CONTEXT_SLUG_INSPECT_WORKTREE: &str = "inspect-worktree";
pub const CONTEXT_SLUG_OPEN_WORKTREE_TAB: &str = "open-worktree-tab";
pub const CONTEXT_SLUG_OPEN_WORKTREE_TERMINAL: &str = "open-worktree-terminal";
pub const CONTEXT_SLUG_REMOVE_WORKTREE: &str = "remove-worktree";
pub const CONTEXT_SLUG_REMOVE_WORKTREE_WITH_BRANCH: &str = "remove-worktree-with-branch";
pub const CONTEXT_SLUG_LOCK_WORKTREE: &str = "lock-worktree";
pub const CONTEXT_SLUG_UNLOCK_WORKTREE: &str = "unlock-worktree";
pub const CONTEXT_SLUG_RUN_AGENT_HERE: &str = "run-agent-here";
pub const CONTEXT_SLUG_COMPARE_WORKTREE: &str = "compare-worktree";
pub const CONTEXT_SLUG_STAGE_FILE: &str = "stage-file";
pub const CONTEXT_SLUG_UNSTAGE_FILE: &str = "unstage-file";
pub const CONTEXT_SLUG_RESTORE_FILE: &str = "restore-file";
pub const CONTEXT_SLUG_STASH_FILES: &str = "stash-files";
pub const CONTEXT_SLUG_STASH_UNTRACKED_FILES: &str = "stash-untracked-files";
pub const CONTEXT_SLUG_IGNORE_FILE: &str = "ignore-file";
pub const CONTEXT_SLUG_OPEN_SETTINGS: &str = "open-settings";
pub const CONTEXT_SLUG_OPEN_RELEASE: &str = "open-release";
pub const CONTEXT_SLUG_FETCH_REMOTE: &str = "fetch-remote";
pub const CONTEXT_SLUG_COPY_REMOTE_URL: &str = "copy-remote-url";
pub const CONTEXT_SLUG_EDIT_REMOTE: &str = "edit-remote";
pub const CONTEXT_SLUG_REMOVE_REMOTE: &str = "remove-remote";
pub const CONTEXT_SLUG_SAVED_EDIT: &str = "saved-edit";
pub const CONTEXT_SLUG_SAVED_MOVE_UP: &str = "saved-move-up";
pub const CONTEXT_SLUG_SAVED_MOVE_DOWN: &str = "saved-move-down";
pub const CONTEXT_SLUG_SAVED_DELETE: &str = "saved-delete";
prefixed_id!(context_mainline_id, CONTEXT_MAINLINE_PREFIX = "context-mainline-", u32);
prefixed_id!(context_item_id, CONTEXT_ITEM_PREFIX = "context-item-", &str);
pub const REPOSITORY_SUBVIEW_ID: &str = "repository-subview";
pub const REPOSITORY_OVERLAY_ID: &str = "repository-overlay";
pub const SCRIM_MODAL_FOCUS_ID: &str = "scrim-modal-focus";
pub const PANEL_MODAL_SCROLL_ID: &str = "panel-modal-scroll";
pub const PANEL_MODAL_SELECTOR: &str = "panel-modal";
pub const AGENTS_OPEN_ID: &str = "agents-open";
pub const INSIGHTS_OPEN_ID: &str = "insights-open";
pub const DEPENDENCIES_OPEN_ID: &str = "dependencies-open";
pub const INSIGHTS_REFRESH_ID: &str = "insights-refresh";
pub const INSIGHTS_PANEL_SELECTOR: &str = "insights-panel";
pub const INSIGHTS_NOTICE_SELECTOR: &str = "insights-notice";
pub const INSIGHTS_STATS_SELECTOR: &str = "insights-stats";
pub const INSIGHTS_CALENDAR_SELECTOR: &str = "insights-calendar";
pub const INSIGHTS_PUNCH_SELECTOR: &str = "insights-punch-card";
pub const INSIGHTS_VOLUME_SELECTOR: &str = "insights-volume";
pub const INSIGHTS_CHURN_SELECTOR: &str = "insights-churn";
pub const INSIGHTS_LARGEST_SELECTOR: &str = "insights-largest";
pub const INSIGHTS_MATCHES_SELECTOR: &str = "insights-matches";
pub const INSIGHTS_CALENDAR_GRID_SELECTOR: &str = "insights-calendar-grid";
pub const INSIGHTS_VOLUME_BARS_SELECTOR: &str = "insights-volume-bars";
pub const INSIGHTS_CHURN_BARS_SELECTOR: &str = "insights-churn-bars";
pub const INSIGHTS_CONTROLS_SELECTOR: &str = "insights-controls";
pub const INSIGHTS_CALENDAR_CELL_SELECTOR: &str = "insights-calendar-cell";
pub const INSIGHTS_GROUP_DAY_SLUG: &str = "day";
pub const INSIGHTS_GROUP_WEEK_SLUG: &str = "week";
pub const INSIGHTS_GROUP_MONTH_SLUG: &str = "month";
pub const INSIGHTS_PRESET_ALL_SLUG: &str = "all";
pub const INSIGHTS_FROM_ID: &str = "insights-from";
pub const INSIGHTS_THROUGH_ID: &str = "insights-through";
pub const INSIGHTS_CLEAR_ID: &str = "insights-clear-selection";
pub const INSIGHTS_SHOW_MORE_ID: &str = "insights-show-more";
pub const INSIGHTS_LOAD_MORE_ID: &str = "insights-load-more";
pub const INSIGHTS_SCROLL_ID: &str = "insights-scroll";
pub const INSIGHTS_BAR_SELECTOR: &str = "insights-dashboard-bar";
pub const INSIGHTS_CI_SELECTOR: &str = "insights-ci";
pub const INSIGHTS_CI_SLOW_SELECTOR: &str = "insights-ci-slow";
pub const INSIGHTS_DEPENDENCIES_SELECTOR: &str = "insights-dependencies";
pub const INSIGHTS_STATE_SELECTOR: &str = "insights-state";
pub const INSIGHTS_SKELETON_SELECTOR: &str = "insights-skeleton";
const INSIGHTS_PUNCH_PREFIX: &str = "insights-punch-";
const INSIGHTS_CALENDAR_COLUMN_PREFIX: &str = "insights-calendar-column-";
prefixed_id!(insights_range_id, INSIGHTS_RANGE_PREFIX = "insights-range-", &str);
prefixed_id!(insights_group_id, INSIGHTS_GROUP_PREFIX = "insights-group-", &str);
prefixed_id!(insights_day_id, INSIGHTS_DAY_PREFIX = "insights-day-", i64);
formatted_id!(insights_punch_id(weekday: u8, hour: u8) -> SharedString, "{INSIGHTS_PUNCH_PREFIX}{weekday}-{hour}");
formatted_id!(insights_calendar_column_selector(index: usize) -> String, "{INSIGHTS_CALENDAR_COLUMN_PREFIX}{index}");
formatted_id!(insights_bar_selector(chart: &str, index: usize) -> String, "{chart}-bar-{index}");
formatted_id!(insights_commit_id(section: &str, oid: &str) -> SharedString, "{section}-{oid}");
prefixed_id!(insights_period_id, INSIGHTS_PERIOD_PREFIX = "insights-period-", i64);
pub const DEPENDENCY_DETAIL_SELECTOR: &str = "dependency-insights-detail";
pub const DEPENDENCY_DETAIL_CLOSE_ID: &str = "dependency-insights-detail-close";
pub const DEPENDENCY_CARD_CLOSE_ID: &str = "dependency-insights-card-close";
pub const DEPENDENCY_CARD_DETAILS_ID: &str = "dependency-insights-card-details";
const DEPENDENCY_STATUS_PREFIX: &str = "dependency-insights-status-";

pub const DEPENDENCY_SURFACE_ROW: &str = "row";
pub const DEPENDENCY_SURFACE_CARD: &str = "card";

formatted_id!(dependency_status_id(surface: &str, key: &str) -> SharedString, "{DEPENDENCY_STATUS_PREFIX}{surface}-{key}");
const DEPENDENCY_ROW_PREFIX: &str = "dependency-insights-row-";

formatted_id!(dependency_row_selector(path: &str) -> String, "{DEPENDENCY_ROW_PREFIX}{path}");

pub const DEPENDENCIES_PANEL_SELECTOR: &str = "dependencies-panel";
pub const DEPENDENCIES_SEARCH_ID: &str = "dependencies-search";
pub const DEPENDENCIES_SIDEBAR_SELECTOR: &str = "dependencies-sidebar";
pub const DEPENDENCIES_SIDEBAR_TOGGLE_ID: &str = "dependencies-sidebar-toggle";
pub const DEPENDENCIES_GROUP_SWITCH_ID: &str = "dependencies-group-switch";
pub const DEPENDENCIES_COMPARE_SWITCH_ID: &str = "dependencies-compare-switch";
pub const DEPENDENCIES_SCAN_MANIFESTS_ID: &str = "dependencies-scan-manifests";
pub const DEPENDENCIES_REFRESH_ADVISORIES_ID: &str = "dependencies-refresh-advisories";
pub const DEPENDENCIES_CONFIG_OPEN_ID: &str = "dependencies-config-open";
pub const DEPENDENCIES_COOLDOWN_HOLD_ID: &str = "dependencies-cooldown-hold";
pub const DEPENDENCIES_COOLDOWN_CARGO_ID: &str = "dependencies-cooldown-cargo";
pub const DEPENDENCIES_COOLDOWN_NPM_ID: &str = "dependencies-cooldown-npm";
pub const DEPENDENCIES_COOLDOWN_BYPASS_ID: &str = "dependencies-cooldown-bypass";
pub const DEPENDENCIES_COOLDOWN_OVERRIDES_ID: &str = "dependencies-cooldown-overrides";
pub const DEPENDENCIES_CONFIG_SELECTOR: &str = "dependencies-config";
pub const DEPENDENCIES_CONFIG_BODY_ID: &str = "dependencies-config-body";
pub const DEPENDENCIES_CONFIG_CANCEL_ID: &str = "dependencies-config-cancel";
pub const DEPENDENCIES_CONFIG_WRITE_ID: &str = "dependencies-config-write";
pub const DEPENDENCIES_CONFIG_EMPTY_SELECTOR: &str = "dependencies-config-empty";
pub const DEPENDENCIES_LIST_ID: &str = "dependencies-list";
pub const DEPENDENCIES_EMPTY_SELECTOR: &str = "dependencies-empty";
pub const DEPENDENCIES_REF_BASE_SELECTOR: &str = "dependencies-ref-base";
pub const DEPENDENCIES_REF_HEAD_SELECTOR: &str = "dependencies-ref-head";
pub const DEPENDENCIES_REF_FILTER_ID: &str = "dependencies-ref-filter";
pub const DEPENDENCIES_REF_SWAP_ID: &str = "dependencies-ref-swap";
pub const DEPENDENCIES_DELTA_SUMMARY_SELECTOR: &str = "dependencies-delta-summary";
pub const DEPENDENCIES_ORIGIN_ID: &str = "dependencies-origin";
pub const DEPENDENCIES_CHIPS_SELECTOR: &str = "dependencies-chips";
pub const DEPENDENCIES_CLEAR_ID: &str = "dependencies-clear";
pub const DEPENDENCIES_EMPTY_CLEAR_ID: &str = "dependencies-empty-clear";

prefixed_id!(dependencies_facet_id, DEPENDENCIES_FACET_PREFIX = "dependencies-facet-", &str);
prefixed_id!(dependencies_chip_id, DEPENDENCIES_CHIP_PREFIX = "dependencies-chip-", &str);
prefixed_id!(dependencies_policy_id, DEPENDENCIES_POLICY_PREFIX = "dependencies-policy-", usize);

pub const DEPENDENCY_POLICY_FORM_ID: &str = "dependency-policy-form";
pub const DEPENDENCY_POLICY_REASON_ID: &str = "dependency-policy-reason";
pub const DEPENDENCY_POLICY_WAIVER_REASON_ID: &str = "dependency-policy-waiver-reason";
pub const DEPENDENCY_POLICY_ACK_ID: &str = "dependency-policy-ack";
pub const DEPENDENCY_POLICY_SAVE_ID: &str = "dependency-policy-save";
pub const DEPENDENCY_POLICY_CANCEL_ID: &str = "dependency-policy-cancel";

prefixed_id!(
    dependency_policy_kind_id,
    DEPENDENCY_POLICY_KIND_PREFIX = "dependency-policy-kind-",
    usize
);
prefixed_id!(
    dependency_policy_scope_id,
    DEPENDENCY_POLICY_SCOPE_PREFIX = "dependency-policy-scope-",
    usize
);
prefixed_id!(
    dependency_policy_days_id,
    DEPENDENCY_POLICY_DAYS_PREFIX = "dependency-policy-days-",
    i64
);
prefixed_id!(
    dependency_policy_extend_id,
    DEPENDENCY_POLICY_EXTEND_PREFIX = "dependency-policy-extend-",
    usize
);
prefixed_id!(
    dependency_policy_remove_id,
    DEPENDENCY_POLICY_REMOVE_PREFIX = "dependency-policy-remove-",
    usize
);
prefixed_id!(
    dependencies_config_tab_id,
    DEPENDENCIES_CONFIG_TAB_PREFIX = "dependencies-config-tab-",
    usize
);
prefixed_id!(dependencies_row_id, DEPENDENCIES_ROW_PREFIX = "dependencies-row-", PackageId);

pub const DEPENDENCIES_TABLE_ID: &str = "dependencies-table";
pub const DEPENDENCIES_PART_HEADER: &str = "header";
pub const DEPENDENCIES_PART_GROUP: &str = "group";
pub const DEPENDENCIES_PART_MENU: &str = "menu";
pub const DEPENDENCIES_PART_REVEAL: &str = "menu-reveal";
pub const DEPENDENCIES_PART_FACET_LABEL: &str = "facet-label";
pub const DEPENDENCIES_PART_MENU_OPEN: &str = "menu-open";
pub const DEPENDENCIES_PART_MENU_COPY: &str = "menu-copy";
pub const DEPENDENCIES_PART_MENU_POLICY: &str = "menu-policy";
pub const DEPENDENCIES_PART_TREE: &str = "tree";
pub const DEPENDENCIES_PART_LOCATION: &str = "location";
pub const DEPENDENCIES_PART_USAGE: &str = "usage";
pub const DEPENDENCIES_PART_FIX: &str = "fix";
pub const DEPENDENCY_STATUS_COLUMN_SELECTOR: &str = "dependency-status-column";
pub const DEPENDENCY_STATUS_NOTE_CHIP_SELECTOR: &str = "dependency-status-note-chip";

formatted_id!(dependencies_part_id(part: &str, index: impl std::fmt::Display) -> SharedString, "dependencies-{part}-{index}");

pub const STACK_TOGGLE_ID: &str = "stack-toggle";
pub const STACK_PANEL_SELECTOR: &str = "stack-panel";
pub const STACK_EMPTY_SELECTOR: &str = "stack-empty";
pub const STACK_UNAVAILABLE_SELECTOR: &str = "stack-unavailable";
pub const STACK_RAIL_SELECTOR: &str = "stack-rail";
pub const STACK_TITLE_SELECTOR: &str = "stack-title";
pub const STACK_NAME_ID: &str = "stack-name";
pub const STACK_INSPECTOR_NAME_ID: &str = "stack-inspector-name";
pub const STACK_PROVENANCE_SELECTOR: &str = "stack-provenance";
pub const STACK_SUBTITLE_SELECTOR: &str = "stack-subtitle";
pub const STACK_UPDATED_SELECTOR: &str = "stack-updated";
pub const STACK_TABLE_SELECTOR: &str = "stack-table";
pub const STACK_INSPECTOR_SELECTOR: &str = "stack-inspector";
pub const STACK_TIMELINE_SELECTOR: &str = "stack-timeline";
pub const STACK_MERGE_MATCHED_SELECTOR: &str = "stack-merge-matched";
pub const STACK_MERGE_UNMATCHED_SELECTOR: &str = "stack-merge-unmatched";
pub const STACK_RESTACK_SUBTREE_ID: &str = "stack-restack-subtree";
pub const STACK_RAIL_COLUMN_ID: &str = "stack-rail-column";
pub const STACK_CENTRE_COLUMN_ID: &str = "stack-centre-column";
const STACK_SIDE_COLUMN_PREFIX: &str = "stack-side-column-";
pub const STACK_CENTRE_SELECTOR: &str = "stack-centre";
pub const STACK_NO_SELECTION_SELECTOR: &str = "stack-no-selection";
pub const STACK_JOIN_GATE_SELECTOR: &str = "stack-join-gate";
const STACK_MODE_PREFIX: &str = "stack-mode-";
const STACK_TABLE_ROW_PREFIX: &str = "stack-table-row-";
const STACK_INSPECTOR_FIELD_PREFIX: &str = "stack-inspector-field-";
formatted_id!(stack_mode_id(index: usize) -> String, "{STACK_MODE_PREFIX}{index}");
formatted_id!(stack_open_pr_id(index: usize) -> String, "{STACK_OPEN_PR_PREFIX}{index}");
formatted_id!(stack_table_row_id(index: usize) -> String, "{STACK_TABLE_ROW_PREFIX}{index}");
formatted_id!(stack_side_column_id(branch: Option<&str>) -> SharedString, "{STACK_SIDE_COLUMN_PREFIX}{branch:?}");
formatted_id!(stack_table_cell_id(index: usize, column: &str) -> String, "{STACK_TABLE_ROW_PREFIX}{index}-{column}");
formatted_id!(stack_inspector_field_id(slug: &str) -> String, "{STACK_INSPECTOR_FIELD_PREFIX}{slug}");
pub const STACK_INPUT_ID: &str = "stack-input";
pub const STACK_REFRESH_ID: &str = "stack-refresh";
pub const STACK_PREVIEW_ID: &str = "stack-preview";
pub const STACK_INSPECTOR_CHECKOUT_ID: &str = "stack-inspector-checkout";
pub const STACK_INSPECTOR_OPEN_PR_ID: &str = "stack-inspector-open-pr";
pub const STACK_INSPECTOR_PR_LINE_ID: &str = "stack-inspector-pr-line";
pub const STACK_APPLY_ID: &str = "stack-apply";
pub const STACK_PREVIEW_SUBMISSION_ID: &str = "stack-preview-submission";
pub const STACK_CHECK_UPSTREAM_ID: &str = "stack-check-upstream";
pub const STACK_SUBMIT_SUBTREE_ID: &str = "stack-submit-subtree";
pub const STACK_SUBMIT_ID: &str = "stack-submit";
pub const STACK_DRAFT_ID: &str = "stack-draft";
pub const MULTIPLAN_DRAFT_ID: &str = "multiplan-draft";
pub const STACK_LAND_ID: &str = "stack-land";
pub const STACK_CONTINUE_LAND_ID: &str = "stack-continue-land";
pub const STACK_STOP_LANDING_ID: &str = "stack-stop-landing";
pub const STACK_FORGET_LANDING_ID: &str = "stack-forget-landing";
pub const STACK_LAND_DIALOG_SELECTOR: &str = "stack-land-dialog";
pub const STACK_LAND_CONFIRM_ID: &str = "stack-land-confirm";
pub const STACK_LAND_CANCEL_ID: &str = "stack-land-cancel";
pub const STACK_PREVIEW_BAR_SELECTOR: &str = "stack-preview-bar";
pub const STACK_SUBMISSION_PROJECTION_SELECTOR: &str = "stack-submission-projection";
pub const STACK_SUBMISSION_ACTIONS_SELECTOR: &str = "stack-submission-actions";
pub const STACK_SUBMISSION_GRID_SELECTOR: &str = "stack-submission-grid";
pub const STACK_IMPORT_ID: &str = "stack-import";
pub const STACK_TRUNK_ROW_SELECTOR: &str = "stack-trunk-row";
pub const STACK_DISCARD_ID: &str = "stack-discard";
pub const STACK_RENAME_ID: &str = "stack-rename";
pub const STACK_MENU_ID: &str = "stack-menu";
pub const STACK_RESTACK_ID: &str = "stack-restack";
pub const STACK_ALERT_SELECTOR: &str = "stack-alert";
pub const STACK_ALERT_PREVIEW_ID: &str = "stack-alert-preview";
const STACK_OPEN_PR_PREFIX: &str = "stack-open-pr-";
pub const STACK_PLAN_ENTRY_ID: &str = "stack-plan-entry";
pub const PR_PLAN_STACK_ID: &str = "pull-request-plan-stack";
pub const REPO_PR_PLAN_STACK_ID: &str = "repo-pull-request-plan-stack";
pub const REPO_PR_TAKE_MARKED_OFFLINE_ID: &str = "repo-pull-request-take-marked-offline";
pub const REPO_PR_RELEASE_REPOSITORY_OFFLINE_ID: &str =
    "repo-pull-request-release-repository-offline";
pub const REPO_PR_RELEASE_CONFIRM_ID: &str = "repo-pull-request-release-confirm";
pub const REPO_PR_RELEASE_CANCEL_ID: &str = "repo-pull-request-release-cancel";
pub const REPO_PR_RELEASE_CONFIRM_SELECTOR: &str = "repo-pull-request-release-confirmation";
pub const REPO_PR_RELEASE_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: REPO_PR_RELEASE_CONFIRM_ID,
    cancel_id: REPO_PR_RELEASE_CANCEL_ID,
    selector: REPO_PR_RELEASE_CONFIRM_SELECTOR,
};
pub const REPO_PR_TAKE_REPOSITORY_OFFLINE_ID: &str = "repo-pull-request-take-repository-offline";
pub const STACK_PLAN_SELECTOR: &str = "stack-plan";
pub const STACK_PLAN_DRAFT_ROW_ID: &str = "stack-plan-draft-row";
pub const STACK_PLAN_BACK_ID: &str = "stack-plan-back";
pub const STACK_PLAN_DISCARD_ID: &str = "stack-plan-discard";
pub const STACK_PLAN_CREATE_ID: &str = "stack-plan-create";
pub const STACK_PLAN_NAME_ID: &str = "stack-plan-name";
pub const STACK_PLAN_ADD_ID: &str = "stack-plan-add";
pub const STACK_PLAN_CONFIRM_ID: &str = "stack-plan-confirm";
pub const STACK_PLAN_CANCEL_ID: &str = "stack-plan-cancel";
pub const STACK_PLAN_CONFIRM_SELECTOR: &str = "stack-plan-confirmation";
pub const STACK_PLAN_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: STACK_PLAN_CONFIRM_ID,
    cancel_id: STACK_PLAN_CANCEL_ID,
    selector: STACK_PLAN_CONFIRM_SELECTOR,
};
const STACK_PLAN_LAYER_PREFIX: &str = "stack-plan-layer-";
pub const STACK_PLAN_PART_UP: &str = "up";
pub const STACK_PLAN_PART_DOWN: &str = "down";
pub const STACK_PLAN_PART_REMOVE: &str = "remove";
pub const STACK_PLAN_PART_PICKER: &str = "picker";
pub const STACK_PLAN_PART_COMMITS: &str = "commits";
pub const STACK_PLAN_PART_BRANCH: &str = "branch";
pub const STACK_PLAN_PART_TITLE: &str = "title";
formatted_id!(stack_plan_layer_id(layer: u64, part: &str) -> String, "{STACK_PLAN_LAYER_PREFIX}{layer}-{part}");
pub const STACK_FORM_SUBMIT_ID: &str = "stack-form-submit";
pub const STACK_FORM_CANCEL_ID: &str = "stack-form-cancel";
pub const STACK_FORM_SELECTOR: &str = "stack-form";
pub const STACK_CONFIRM_ID: &str = "stack-confirm";
pub const STACK_CANCEL_ID: &str = "stack-cancel";
pub const STACK_CONFIRM_SELECTOR: &str = "stack-confirmation";
pub const STACK_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: STACK_CONFIRM_ID,
    cancel_id: STACK_CANCEL_ID,
    selector: STACK_CONFIRM_SELECTOR,
};
const STACK_ROW_PREFIX: &str = "stack-row-";
const STACK_BRANCH_PREFIX: &str = "stack-branch-";
const STACK_BRANCH_ROW_PREFIX: &str = "stack-branch-row-";
const STACK_OPERATION_PREFIX: &str = "stack-operation-";
const STACK_CANDIDATE_PREFIX: &str = "stack-candidate-";
const STACK_RESTORE_PREFIX: &str = "stack-restore-";
const STACK_RESTORE_BRANCHES_PREFIX: &str = "stack-restore-branches-";
pub const STACK_RESTORE_OVERFLOW_ID: &str = "stack-restore-overflow";
pub const STACK_CANDIDATE_OVERFLOW_ID: &str = "stack-candidate-overflow";
pub const STACK_RESTORE_EMPTY_SELECTOR: &str = "stack-restore-empty";
const STACK_ATTENTION_PREFIX: &str = "stack-attention-";
const STACK_IMPORT_REVIEW_PREFIX: &str = "stack-import-review-";
const STACK_REJECTED_PREFIX: &str = "stack-rejected-";
const STACK_PAUSE_PREFIX: &str = "stack-pause-";
const STACK_PAUSE_DETAIL_PREFIX: &str = "stack-pause-detail-";
const STACK_STEP_PREFIX: &str = "stack-step-";
const STACK_CLEAN_UP_PREFIX: &str = "stack-clean-up-";
const STACK_RECOVERY_PREFIX: &str = "stack-recovery-";
const STACK_COMMIT_PREFIX: &str = "stack-commit-";
macro_rules! indexed_stack_ids {
    ($($id:ident, $action:ident, $prefix:expr;)*) => {
        $(
            pub fn $id(index: usize) -> String {
                format!("{}{index}", $prefix)
            }
            pub fn $action(index: usize, slug: &str) -> SharedString {
                SharedString::from(format!("{}{index}-{slug}", $prefix))
            }
        )*
    };
}
indexed_stack_ids! {
    stack_branch_id, stack_branch_action_id, STACK_BRANCH_PREFIX;
    stack_operation_id, stack_operation_action_id, STACK_OPERATION_PREFIX;
    stack_candidate_id, stack_candidate_action_id, STACK_CANDIDATE_PREFIX;
    stack_attention_id, stack_attention_action_id, STACK_ATTENTION_PREFIX;
    stack_import_review_id, stack_import_review_action_id, STACK_IMPORT_REVIEW_PREFIX;
    stack_rejected_id, stack_rejected_action_id, STACK_REJECTED_PREFIX;
    stack_restore_id, stack_restore_action_id, STACK_RESTORE_PREFIX;
    stack_restore_branches_id, stack_restore_branches_action_id, STACK_RESTORE_BRANCHES_PREFIX;
    stack_pause_id, stack_pause_action_id, STACK_PAUSE_PREFIX;
    stack_pause_detail_id, stack_pause_detail_action_id, STACK_PAUSE_DETAIL_PREFIX;
    stack_step_id, stack_step_action_id, STACK_STEP_PREFIX;
    stack_clean_up_id, stack_clean_up_action_id, STACK_CLEAN_UP_PREFIX;
    stack_recovery_id, stack_recovery_action_id, STACK_RECOVERY_PREFIX;
}
formatted_id!(stack_branch_row_id(index: usize) -> String, "{STACK_BRANCH_ROW_PREFIX}{index}");
prefixed_id!(stack_lane_toggle_id, STACK_LANE_PREFIX = "stack-lane-", usize);
formatted_id!(stack_row_id(index: usize) -> String, "{STACK_ROW_PREFIX}{index}");
formatted_id!(stack_chip_id(branch: usize, chip: usize) -> String, "{STACK_BRANCH_PREFIX}{branch}-chip-{chip}");
formatted_id!(stack_candidate_chip_id(candidate: usize, chip: usize) -> String, "{STACK_CANDIDATE_PREFIX}{candidate}-chip-{chip}");
formatted_id!(stack_commit_id(branch: usize, commit: usize) -> String, "{STACK_COMMIT_PREFIX}{branch}-{commit}");
formatted_id!(stack_commit_action_id(branch: usize, commit: usize) -> SharedString, "{STACK_COMMIT_PREFIX}{branch}-{commit}-open");
pub const REVIEW_ROOT_SELECTOR: &str = "review-root";
pub const REVIEW_HEADER_SELECTOR: &str = "review-header";
pub const REVIEW_TREE_SELECTOR: &str = "review-tree";
pub const REVIEW_LOADING_SELECTOR: &str = "review-loading";
pub const REVIEW_UNAVAILABLE_SELECTOR: &str = "review-unavailable";
pub const REVIEW_SIGN_IN_RETRY_ID: &str = "review-sign-in-retry";
pub const REVIEW_SIDE_SELECTOR: &str = "review-side";
pub const REVIEW_SIDE_TABS_ID: &str = "review-side-tabs";
pub const REVIEW_PROGRESS_SELECTOR: &str = "review-progress";
pub const REVIEW_TREE_HANDLE_ID: &str = "review-tree-handle";
pub const REVIEW_SIDE_HANDLE_ID: &str = "review-side-handle";
pub const REVIEW_PREVIEW_HANDLE_ID: &str = "review-preview-handle";
pub const REVIEW_PREVIEW_DOCK_SELECTOR: &str = "review-preview-dock";
pub const REVIEW_PREVIEW_PAGE_SELECTOR: &str = "review-preview-page";
pub const REVIEW_PREVIEW_DETAILS_ID: &str = "review-preview-details";
pub const REVIEW_PREVIEW_SIDE_PREFIX: &str = "review-preview-side-";
pub const REVIEW_PREVIEW_BACK_ID: &str = "review-preview-back";
pub const REVIEW_PREVIEW_FORWARD_ID: &str = "review-preview-forward";
pub const REVIEW_PREVIEW_RELOAD_ID: &str = "review-preview-reload";
pub const REVIEW_PREVIEW_FILE_PREVIOUS_ID: &str = "review-preview-file-previous";
pub const REVIEW_PREVIEW_LOGS_ID: &str = "review-preview-logs";
pub const REVIEW_PREVIEW_VIEWPORT_PREFIX: &str = "review-preview-viewport-";
pub const REVIEW_PREVIEW_ROUTE_PREFIX: &str = "review-preview-route-";
pub const PR_PREVIEW_COMPARE_COPY_ID: &str = "pr-preview-compare-copy";
pub const REVIEW_PREVIEW_FILE_NEXT_ID: &str = "review-preview-file-next";
pub const REVIEW_DRAFTS_ID: &str = "review-drafts";
pub const REVIEW_DISCARD_ID: &str = "review-discard";
pub const REVIEW_PENDING_FOOTER_SELECTOR: &str = "review-pending-footer";
pub const REVIEW_MORE_ID: &str = "review-more";
pub const REVIEW_PREVIEW_ID: &str = "review-preview";
pub const REVIEW_PATCH_ID: &str = "review-patch";
pub const REVIEW_PREVIEW_INSTALL_ID: &str = "review-preview-install";
pub const REVIEW_PREVIEW_CARD_SELECTOR: &str = "review-preview-card";
pub const REVIEW_PREVIEW_CARD_KEY: &str = "preview-runtime";
pub const REVIEW_PREVIEW_INSTALL_CONFIRM_ID: &str = "review-preview-install-confirm";
pub const REVIEW_PREVIEW_INSTALL_CANCEL_ID: &str = "review-preview-install-cancel";
pub const REVIEW_PREVIEW_INSTALL_SELECTOR: &str = "review-preview-install-confirmation";
pub const REVIEW_PREVIEW_INSTALL_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: REVIEW_PREVIEW_INSTALL_CONFIRM_ID,
    cancel_id: REVIEW_PREVIEW_INSTALL_CANCEL_ID,
    selector: REVIEW_PREVIEW_INSTALL_SELECTOR,
};
pub const REVIEW_UNSENT_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: "review-unsent-discard",
    cancel_id: "review-unsent-keep",
    selector: "review-unsent-confirmation",
};
pub const REVIEW_SUBMIT_DRAFTS_ID: &str = "review-submit-drafts";
pub const REVIEW_SUBMIT_DRAFTS_FRAME_ID: &str = "review-submit-drafts-frame";
pub const REVIEW_CHECK_RERUN_CONFIRM_ID: &str = "review-check-rerun-confirm";
pub const REVIEW_CHECK_RERUN_CANCEL_ID: &str = "review-check-rerun-cancel";
pub const REVIEW_CHECK_RERUN_CONFIRM_SELECTOR: &str = "review-check-rerun-confirmation";
pub const REVIEW_CHECK_RERUN_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: REVIEW_CHECK_RERUN_CONFIRM_ID,
    cancel_id: REVIEW_CHECK_RERUN_CANCEL_ID,
    selector: REVIEW_CHECK_RERUN_CONFIRM_SELECTOR,
};
pub const REVIEW_CREDENTIAL_ID: &str = "review-credential";
pub const REVIEW_ISSUES_SELECTOR: &str = "review-issues";
pub const REVIEW_ISSUE_ROW_PREFIX: &str = "review-issue-row-";
pub const REVIEW_COPY_OID_MENU_ID: &str = "review-copy-oid-menu";
pub const REVIEW_COPY_LINK_ID: &str = "review-copy-link";
pub const REVIEW_FILES_EMPTY_SELECTOR: &str = "review-files-empty";
pub const REVIEW_SELECT_FILE_SELECTOR: &str = "review-select-file";
pub const REVIEW_NOTICE_SELECTOR: &str = "review-notice";
pub const REVIEW_BACK_ID: &str = "review-back";
pub const REVIEW_REFRESH_ID: &str = "review-refresh";
pub const REVIEW_OPEN_PROVIDER_ID: &str = "review-open-provider";
pub const REVIEW_COPY_OID_ID: &str = "review-copy-oid";
pub const REVIEW_LINK_REPOSITORY_ID: &str = "review-link-repository";
pub const REVIEW_REANALYZE_ID: &str = "review-reanalyze";
pub const REVIEW_DRAFTS_SAVED_ID: &str = "review-drafts-saved";
pub const REVIEW_PREVIOUS_FILE_ID: &str = "review-previous-file";
pub const REVIEW_NEXT_FILE_ID: &str = "review-next-file";
pub const REVIEW_TREE_TOGGLE_ID: &str = "review-tree-toggle";
pub const REVIEW_MODE_FILES_ID: &str = "review-mode-files";
pub const REVIEW_MODE_CONSTELLATION_ID: &str = "review-mode-constellation";
pub const NODE_CANVAS_SELECTOR: &str = "node-canvas";
pub const NODE_CANVAS_FIT_ID: &str = "node-canvas-fit";
pub const NODE_CANVAS_FIT_WIDTH_ID: &str = "node-canvas-fit-width";
pub const NODE_CANVAS_ZOOM_IN_ID: &str = "node-canvas-zoom-in";
pub const NODE_CANVAS_ZOOM_RESET_ID: &str = "node-canvas-zoom-reset";
pub const NODE_CANVAS_ZOOM_OUT_ID: &str = "node-canvas-zoom-out";
pub const NODE_CANVAS_MINIMAP_SELECTOR: &str = "node-canvas-minimap";
pub const NODE_CANVAS_ANALYSE_ID: &str = "node-canvas-analyse";
pub const NODE_CANVAS_STATE_SELECTOR: &str = "node-canvas-state";
pub const KEY_PLUS: &str = "+";
pub const KEY_EQUALS: &str = "=";
pub const KEY_MINUS: &str = "-";
pub const KEY_ZERO: &str = "0";
pub const KEY_LEFT: &str = "left";
pub const KEY_DELETE: &str = "delete";
pub const KEY_BACKSPACE: &str = "backspace";
pub const KEY_RIGHT: &str = "right";

prefixed_id!(review_file_id, REVIEW_FILE_PREFIX = "review-file-", usize);
prefixed_id!(review_directory_id, REVIEW_DIRECTORY_PREFIX = "review-directory-", &str);

pub const REVIEW_TREE_LIST_ID: &str = "review-tree-list";
pub const REVIEW_MARK_TOGGLE_ID: &str = "review-mark-toggle";
pub const REVIEW_SIDE_BODY_ID: &str = "review-side-body";
pub const REVIEW_CHECK_LOG_LIST_ID: &str = "review-check-log-list";
pub const REVIEW_CHECK_LOG_OUTLINE_ID: &str = "review-check-log-outline";
pub const REVIEW_CHECK_LOG_CLOSE_ID: &str = "review-check-log-close";
pub const REVIEW_CHECK_LOG_PREVIOUS_ERROR_ID: &str = "review-check-log-previous-error";
pub const REVIEW_CHECK_LOG_NEXT_ERROR_ID: &str = "review-check-log-next-error";
pub const REVIEW_CHECK_LOG_TIMESTAMPS_ID: &str = "review-check-log-timestamps";
pub const REVIEW_CHECK_LOG_WRAP_ID: &str = "review-check-log-wrap";
pub const REVIEW_CHECK_LOG_COPY_ID: &str = "review-check-log-copy";
pub const REVIEW_CHECK_LOG_FOLD_ID: &str = "review-check-log-fold";
pub const REVIEW_CHECK_LOG_MODAL_SELECTOR: &str = "review-check-log-modal";
pub const REVIEW_CHECK_LOG_BROWSER_ID: &str = "review-check-log-browser";
pub const REVIEW_CHECK_LOG_RERUN_ID: &str = "review-check-log-rerun";
pub const REVIEW_CHECK_LOG_EMPTY_SELECTOR: &str = "review-check-log-empty";
pub const REVIEW_SIDE_TAB_OVERVIEW_ID: &str = "review-side-tab-overview";
pub const REVIEW_SIDE_TAB_THREADS_ID: &str = "review-side-tab-threads";
pub const REVIEW_SIDE_TAB_COMMITS_ID: &str = "review-side-tab-commits";
pub const REVIEW_COMMITS_ALL_ID: &str = "review-commits-all";
pub const REVIEW_COMMITS_LIST_ID: &str = "review-commits-list";
pub const REVIEW_COMMITS_EMPTY_SELECTOR: &str = "review-commits-empty";
pub const REVIEW_SIDE_TAB_CHECKS_ID: &str = "review-side-tab-checks";
pub const REVIEW_SIDE_TAB_PENDING_ID: &str = "review-side-tab-pending";
pub const REVIEW_SIDE_TAB_ANALYSIS_ID: &str = "review-side-tab-analysis";
pub const REVIEW_NOTES_SELECTOR: &str = "review-notes";
pub const REVIEW_NOTES_AGAIN_ID: &str = "review-notes-again";
formatted_id!(review_note_go_id(note: &str) -> SharedString, "review-note-go-{note}");
formatted_id!(review_note_hide_id(note: &str) -> SharedString, "review-note-hide-{note}");
pub const AUTOMATIC_REVIEW_DEFAULT_ID: &str = "automatic-review-default";
pub const AUTOMATIC_REVIEW_REQUESTED_ID: &str = "automatic-review-requested";
pub const AUTOMATIC_REVIEW_OWN_ID: &str = "automatic-review-own";
pub const AUTOMATIC_REVIEW_STRICTNESS_ID: &str = "automatic-review-strictness";
pub const AUTOMATIC_REVIEW_ACCOUNT_ID: &str = "automatic-review-account";
pub const AUTOMATIC_REVIEW_MODEL_ID: &str = "automatic-review-model";
pub const AUTOMATIC_REVIEW_LIMIT_ID: &str = "automatic-review-limit";
pub const AUTOMATIC_REVIEW_FORGET_ID: &str = "automatic-review-forget";
pub const REVIEW_ANALYSIS_EMPTY_SELECTOR: &str = "review-analysis-empty";
pub const REVIEW_STACK_CLOSE_ID: &str = "review-stack-close";
pub const REVIEW_STACK_KEYS_ID: &str = "review-stack-keys";
pub const REVIEW_STACK_CHOICE_ID: &str = "review-stack-choice";
pub const REVIEW_OPEN_RUN_ID: &str = "review-open-run";
pub const REVIEW_STACK_LINK_ID: &str = "review-stack-link";
pub const REVIEW_LIST_PREVIOUS_ID: &str = "review-list-previous";
pub const REVIEW_LIST_NEXT_ID: &str = "review-list-next";
pub const REVIEW_LIST_POSITION_ID: &str = "review-list-position";
pub const REVIEW_VERDICT_MENU_ID: &str = "review-verdict-menu";
pub const REVIEW_GROUPS_TOGGLE_ID: &str = "review-groups-toggle";
pub const REVIEW_GROUP_SCOPE_ID: &str = "review-group-scope";
pub const REVIEW_TREE_SCOPE_CLEAR_ID: &str = "review-tree-scope-clear";
const REVIEW_GROUP_SECTION_PREFIX: &str = "review-group-section-";
pub const REVIEW_PENDING_EMPTY_SELECTOR: &str = "review-pending-empty";
pub const REVIEW_THREADS_EMPTY_SELECTOR: &str = "review-threads-empty";
pub const REVIEW_CHECKS_EMPTY_SELECTOR: &str = "review-checks-empty";
const REVIEW_COMMENT_BODY_PREFIX: &str = "review-comment-body-";
const THREAD_CONTROL_DIFF_PREFIX: &str = "diff-thread-control-";
const THREAD_CONTROL_SIDE_PREFIX: &str = "review-thread-control-";
const THREAD_CONTROL_EXPAND: &str = "expand";
const THREAD_CONTROL_HIDE: &str = "hide";
const THREAD_CONTROL_EDIT: &str = "edit";
const THREAD_CONTROL_APPLY: &str = "apply";
const THREAD_CONTROL_REPLY: &str = "reply";
const THREAD_CONTROL_RESOLVE: &str = "resolve";
const THREAD_CONTROL_MINIMIZE: &str = "minimize";
const THREAD_CONTROL_DELETE: &str = "delete";
const THREAD_CONTROL_DISMISS_REVIEW: &str = "dismiss-review";
const THREAD_CONTROL_CONFIRM: &str = "confirm";
const THREAD_CONTROL_CANCEL: &str = "cancel";
const THREAD_CONTROL_REACT: &str = "react-";
const THREAD_CONTROL_ADD_REACTION: &str = "add-reaction";
const THREAD_CONTROL_CLASSIFIER: &str = "classifier-";
const THREAD_CONTROL_OPEN_AGENT_THREAD: &str = "open-agent-thread";
const THREAD_CONTROL_SEND_TO_AGENT: &str = "send-to-agent";
const DIFF_THREAD_BODY_PREFIX: &str = "diff-thread-body-";
const LOCAL_REVIEW_COMMENT_BODY_PREFIX: &str = "local-review-comment-body-";

formatted_id!(review_comment_body_id(thread: usize, comment: usize) -> SharedString, "{REVIEW_COMMENT_BODY_PREFIX}{thread}-{comment}");
prefixed_id!(diff_thread_id, DIFF_THREAD_PREFIX = "diff-thread-", usize);
formatted_id!(diff_thread_body_id(thread: usize, comment: usize) -> SharedString, "{DIFF_THREAD_BODY_PREFIX}{thread}-{comment}");

crate::model::enum_metadata! {
    #[derive(Debug, Clone, Copy)]
    pub enum ThreadControl {
        Expand => (THREAD_CONTROL_EXPAND.to_owned(),),
        Hide => (THREAD_CONTROL_HIDE.to_owned(),),
        Edit => (THREAD_CONTROL_EDIT.to_owned(),),
        Apply => (THREAD_CONTROL_APPLY.to_owned(),),
        Reply => (THREAD_CONTROL_REPLY.to_owned(),),
        Resolve => (THREAD_CONTROL_RESOLVE.to_owned(),),
        Minimize => (THREAD_CONTROL_MINIMIZE.to_owned(),),
        Delete => (THREAD_CONTROL_DELETE.to_owned(),),
        DismissReview => (THREAD_CONTROL_DISMISS_REVIEW.to_owned(),),
        Confirm => (THREAD_CONTROL_CONFIRM.to_owned(),),
        Cancel => (THREAD_CONTROL_CANCEL.to_owned(),),
        React(slot: usize) => (format!("{THREAD_CONTROL_REACT}{slot}"),),
        AddReaction => (THREAD_CONTROL_ADD_REACTION.to_owned(),),
        Classifier(slot: usize) => (format!("{THREAD_CONTROL_CLASSIFIER}{slot}"),),
        SendToAgent => (THREAD_CONTROL_SEND_TO_AGENT.to_owned(),),
        OpenAgentThread => (THREAD_CONTROL_OPEN_AGENT_THREAD.to_owned(),),
    }
    suffix: String = 0;
}

pub fn thread_control_id(
    side_pane: bool,
    thread: usize,
    comment: usize,
    control: ThreadControl,
) -> SharedString {
    let prefix = if side_pane { THREAD_CONTROL_SIDE_PREFIX } else { THREAD_CONTROL_DIFF_PREFIX };
    SharedString::from(format!("{prefix}{thread}-{comment}-{}", control.suffix()))
}

prefixed_id!(diff_thread_full_id, DIFF_THREAD_FULL_PREFIX = "diff-thread-full-", usize);
prefixed_id!(review_pending_body_id, REVIEW_PENDING_BODY_PREFIX = "review-pending-body-", usize);
formatted_id!(local_review_comment_body_id(thread: usize, comment: usize) -> SharedString, "{LOCAL_REVIEW_COMMENT_BODY_PREFIX}{thread}-{comment}");
prefixed_id!(review_thread_id, REVIEW_THREAD_PREFIX = "review-thread-", usize);
prefixed_id!(review_pending_edit_id, REVIEW_PENDING_EDIT_PREFIX = "review-pending-edit-", usize);
prefixed_id!(
    review_pending_delete_id,
    REVIEW_PENDING_DELETE_PREFIX = "review-pending-delete-",
    usize
);
prefixed_id!(
    review_pending_on_file_id,
    REVIEW_PENDING_ON_FILE_PREFIX = "review-pending-on-file-",
    usize
);
prefixed_id!(review_pending_field_id, REVIEW_PENDING_FIELD_PREFIX = "review-pending-field-", usize);
prefixed_id!(review_pending_save_id, REVIEW_PENDING_SAVE_PREFIX = "review-pending-save-", usize);
prefixed_id!(
    review_pending_cancel_id,
    REVIEW_PENDING_CANCEL_PREFIX = "review-pending-cancel-",
    usize
);
prefixed_id!(
    review_pending_recovery_id,
    REVIEW_PENDING_RECOVERY_PREFIX = "review-pending-recovery-",
    usize
);
prefixed_id!(review_group_id, REVIEW_GROUP_PREFIX = "review-group-", usize);
prefixed_id!(review_group_file_id, REVIEW_GROUP_FILE_PREFIX = "review-group-file-", usize);
prefixed_id!(review_group_notes_id, REVIEW_GROUP_NOTES_PREFIX = "review-group-notes-", usize);
formatted_id!(review_group_section_id(file: usize, section: usize) -> SharedString, "{REVIEW_GROUP_SECTION_PREFIX}{file}-{section}");
prefixed_id!(review_stack_layer_id, REVIEW_STACK_LAYER_PREFIX = "review-stack-layer-", usize);
formatted_id!(stack_layer_row_selector(branch: &str) -> String, "stack-layer-row-{branch}");
prefixed_id!(review_run_id, REVIEW_RUN_PREFIX = "review-run-", usize);
prefixed_id!(review_check_bar_id, REVIEW_CHECK_BAR_PREFIX = "review-check-bar-", usize);
prefixed_id!(
    review_check_log_step_id,
    REVIEW_CHECK_LOG_STEP_PREFIX = "review-check-log-step-",
    usize
);
prefixed_id!(
    review_check_log_entry_id,
    REVIEW_CHECK_LOG_ENTRY_PREFIX = "review-check-log-entry-",
    usize
);
prefixed_id!(
    review_check_log_group_id,
    REVIEW_CHECK_LOG_GROUP_PREFIX = "review-check-log-group-",
    usize
);
prefixed_id!(review_check_id, REVIEW_CHECK_PREFIX = "review-check-", usize);

pub const REVIEW_VERDICT_PREFIX: &str = "review-verdict-";
pub const REVIEW_CONVERSATION_COMMENT_ID: &str = "review-conversation-comment";
pub const REVIEW_THREADS_COMPOSE_ID: &str = "review-threads-compose";
pub const REVIEW_THREADS_TOOLBAR_ID: &str = "review-threads-toolbar";
pub const REVIEW_THREADS_CLEAR_ID: &str = "review-threads-clear";
pub const REVIEW_THREADS_EXPAND_ID: &str = "review-threads-expand";
pub const REVIEW_THREADS_COLLAPSE_ID: &str = "review-threads-collapse";
prefixed_id!(review_thread_filter_id, REVIEW_THREAD_FILTER_PREFIX = "review-thread-filter-", usize);
pub const REVIEW_PROVIDER_PENDING_ID: &str = "review-provider-pending";
pub const REVIEW_PROVIDER_PENDING_EDIT_ID: &str = "review-provider-pending-edit";
pub const REVIEW_PROVIDER_PENDING_DELETE_ID: &str = "review-provider-pending-delete";
pub const REVIEW_PROVIDER_PENDING_CONFIRM_ID: &str = "review-provider-pending-confirm";
pub const REVIEW_PROVIDER_PENDING_CANCEL_ID: &str = "review-provider-pending-cancel";
pub const REVIEW_PROVIDER_PENDING_COMMENT_ID: &str = "review-provider-pending-comment";
pub const REVIEW_PROVIDER_PENDING_APPROVE_ID: &str = "review-provider-pending-approve";
pub const REVIEW_PROVIDER_PENDING_REQUEST_CHANGES_ID: &str =
    "review-provider-pending-request-changes";
pub const REVIEW_COMPOSER_NOW_ID: &str = "review-composer-now";
pub const REVIEW_SUBMIT_BODY_ID: &str = "review-submit-body";
pub const REVIEW_COMPOSER_FIELD_ID: &str = "review-composer-field";
pub const REVIEW_COMPOSER_SAVE_ID: &str = "review-composer-save";
pub const REVIEW_COMPOSER_SUGGEST_ID: &str = "review-composer-suggest";
pub const REVIEW_COMPOSER_CANCEL_ID: &str = "review-composer-cancel";
pub const REVIEW_SUBMIT_CANCEL_ID: &str = "review-submit-cancel";
pub const REVIEW_SUBMIT_CONFIRM_ID: &str = "review-submit-confirm";
pub const REPO_PR_DESCRIPTION_ID: &str = "repo-pr-description";
const OUTBOX_CONFLICT_PREFIX: &str = "outbox-conflict-";
const OUTBOX_ACTION_PREFIX: &str = "outbox-action-";

formatted_id!(outbox_conflict_selector(key: &str) -> String, "{OUTBOX_CONFLICT_PREFIX}{key}");
formatted_id!(outbox_action_id(key: &str, label: &str) -> SharedString, "{OUTBOX_ACTION_PREFIX}{key}-{label}");
formatted_id!(verdict_id(prefix: &str, slug: &str) -> SharedString, "{prefix}{slug}");

pub const REPO_PR_OPEN_ID: &str = "repo-pr-open";
pub const REPO_PR_SYNC_ID: &str = "repo-pr-sync";
pub const REPO_PR_RETRY_ID: &str = "repo-pr-retry";
pub const REPO_PR_SEARCH_ID: &str = "repo-pr-search";
pub const REPO_PR_QUERY_SUGGESTIONS_ID: &str = "repo-pr-query-suggestions";
pub const REPO_PR_QUERY_SUGGESTION_ROWS_ID: &str = "repo-pr-query-suggestion-rows";
pub const REPO_PR_REVIEWER_SUGGESTIONS_ID: &str = "repo-pr-reviewer-suggestions";
pub const REPO_PR_QUERY_FIX_ID: &str = "repo-pr-query-fix";
pub const REPO_PR_CLEAR_FILTERS_ID: &str = "repo-pr-clear-filters";
pub const REPO_PR_SHOW_OPEN_ONLY_ID: &str = "repo-pr-show-open-only";
pub const REPO_PR_SHOW_ALL_STATES_ID: &str = "repo-pr-show-all-states";
pub const REPO_PR_FACET_FILTER_ID: &str = "repo-pr-facet-filter";
pub const REPO_PR_VIEW_SAVE_ID: &str = "repo-pr-view-save";
pub const REPO_PR_VIEW_NAMING_SELECTOR: &str = "repo-pr-view-naming";
pub const REPO_PR_VIEW_NAME_ID: &str = "repo-pr-view-name";
pub const REPO_PR_VIEW_NAMING_SUBMIT_ID: &str = "repo-pr-view-naming-submit";
pub const REPO_PR_VIEW_NAMING_CANCEL_ID: &str = "repo-pr-view-naming-cancel";
pub const REPO_PR_LOCAL_TITLE_ID: &str = "repo-pr-local-title";
pub const NEW_PR_FORM_SELECTOR: &str = "new-pr-form";
pub const NEW_PR_SCROLL_ID: &str = "new-pr-scroll";
pub const NEW_PR_REVIEWER_CHIPS_ID: &str = "new-pr-reviewer-chips";
pub const NEW_PR_LABEL_CHIPS_ID: &str = "new-pr-label-chips";
pub const NEW_PR_PREVIEW_SCROLL_ID: &str = "new-pr-preview-scroll";
pub const NEW_PR_PEOPLE_ID: &str = "new-pr-people";
pub const NEW_PR_BASE_ID: &str = "new-pr-base";
pub const NEW_PR_TITLE_ID: &str = "new-pr-title";
pub const NEW_PR_BODY_ID: &str = "new-pr-body";
pub const NEW_PR_PREVIEW_ID: &str = "new-pr-preview";
prefixed_id!(
    new_pr_reviewer_suggestion_id,
    NEW_PR_REVIEWER_SUGGESTION_PREFIX = "new-pr-reviewer-suggestion-",
    usize
);
prefixed_id!(
    new_pr_label_suggestion_id,
    NEW_PR_LABEL_SUGGESTION_PREFIX = "new-pr-label-suggestion-",
    usize
);
pub const NEW_PR_REVIEWER_SUGGESTIONS_ID: &str = "new-pr-reviewer-suggestions";
pub const NEW_PR_LABEL_SUGGESTIONS_ID: &str = "new-pr-label-suggestions";
pub const NEW_PR_REVIEWER_REMOVE_PREFIX: &str = "new-pr-reviewer-remove-";
pub const NEW_PR_LABEL_REMOVE_PREFIX: &str = "new-pr-label-remove-";
pub const NEW_PR_REVIEWERS_ID: &str = "new-pr-reviewers";
pub const NEW_PR_LABELS_ID: &str = "new-pr-labels";
pub const NEW_PR_DRAFT_ID: &str = "new-pr-draft";
pub const NEW_PR_PUSH_ID: &str = "new-pr-push";
pub const NEW_PR_TARGET_ID: &str = "new-pr-target";
pub const NEW_PR_TEMPLATE_ID: &str = "new-pr-template";
pub const NEW_PR_OPEN_EXISTING_ID: &str = "new-pr-open-existing";
pub const NEW_PR_CANCEL_ID: &str = "new-pr-cancel";
pub const NEW_PR_CREATE_ID: &str = "new-pr-create";
pub const PR_TEXT_TAKE_SERVER_ID: &str = "pr-text-take-server";
pub const PR_TEXT_EDIT_ID: &str = "pr-text-edit";
pub const REPO_PR_LOCAL_CANCEL_ID: &str = "repo-pr-local-cancel";
pub const REPO_PR_LOCAL_BASE_ID: &str = "repo-pr-local-base";
pub const REPO_PR_LOCAL_HEAD_ID: &str = "repo-pr-local-head";
pub const REPO_PR_MORE_ID: &str = "repo-pr-more";
pub const REPO_PR_REVIEWER_INPUT_ID: &str = "repo-pr-reviewer-input";
pub const REPO_PR_REVIEWER_REMOVE_PREFIX: &str = "repo-pr-reviewer-remove-";
pub const REPO_PR_LABEL_INPUT_ID: &str = "repo-pr-label-input";
pub const REPO_PR_LABEL_REMOVE_PREFIX: &str = "repo-pr-label-remove-";
pub const REPO_PR_COMMENT_INPUT_ID: &str = "repo-pr-comment-input";
pub const REPO_PR_COMMENT_CANCEL_ID: &str = "repo-pr-comment-cancel";
pub const REPO_PR_COMMENT_POST_ID: &str = "repo-pr-comment-post";
pub const REPO_PR_ACTION_PREFIX: &str = "repo-pr-action-";
pub const REPO_PR_MERGE_METHODS_ID: &str = "repo-pr-merge-methods";
pub const PR_ACTION_CONFIRM_ID: &str = "repo-pr-action-confirm";
pub const PR_ACTION_CANCEL_ID: &str = "repo-pr-action-cancel";
pub const PR_ACTION_CONFIRM_SELECTOR: &str = "repo-pr-action-confirmation";
pub const PR_ACTION_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: PR_ACTION_CONFIRM_ID,
    cancel_id: PR_ACTION_CANCEL_ID,
    selector: PR_ACTION_CONFIRM_SELECTOR,
};
pub const REPO_PR_DETAIL_EMPTY_SELECTOR: &str = "repo-pr-detail-empty";
pub const REPO_PR_DETAIL_SPLIT_HANDLE_ID: &str = "repo-pr-detail-split-handle";
pub const REPO_PR_OPEN_REVIEW_ID: &str = "repo-pr-open-review";
pub const REPO_PR_ASIDE_SELECTOR: &str = "repo-pr-aside";
pub const REPO_PR_DETAIL_ID: &str = "repo-pr-detail";
pub const REPO_PR_CONVERSATION_COMMENT_PREFIX: &str = "repo-pr-conversation-comment-";
pub const REPO_PR_DETAIL_SCROLL_ID: &str = "repo-pr-detail-scroll";
pub const REPO_PR_ISSUES_ID: &str = "repo-pr-issues";
pub const TITLE_ISSUES_ID: &str = "title-issues";
pub const CANDIDATE_TITLE_ISSUES_ID: &str = "candidate-title-issues";

pub fn stack_candidate_number_id(index: usize, number: i32) -> SharedString {
    SharedString::from(format!("stack-candidate-{index}-pull-request-{number}"))
}

pub fn stack_overview_open_id(group: usize, position: usize) -> SharedString {
    SharedString::from(format!("stack-overview-{group}-open-{position}"))
}
pub const REPO_PR_PANEL_SELECTOR: &str = "repo-pr-panel";
pub const REPO_PR_NOTICE_SELECTOR: &str = "repo-pr-notice";
pub const REPO_PR_LOCAL_SELECTOR: &str = "repo-pr-local";
pub const REPO_PR_ROW_PREFIX: &str = "repo-pr-";
pub const REPO_PR_LOCAL_OPEN_ID: &str = "repo-pr-local-open";
pub const REPO_PR_LOCAL_SCROLL_ID: &str = "repo-pr-local-scroll";
pub const REPO_PR_LOCAL_CREATE_ID: &str = "repo-pr-local-create";
pub const REPO_PR_LOCAL_FORM_SELECTOR: &str = "repo-pr-local-form";
pub const PR_SHOW_ALL_ID: &str = "pr-show-all";
pub const PR_OPEN_ACCOUNTS_ID: &str = "pr-open-accounts";
pub const PR_NO_ACCOUNT_SELECTOR: &str = "pr-no-account";
pub const PR_LOADING_SELECTOR: &str = "pr-loading";
pub const REPO_PR_DETAIL_LOADING_SELECTOR: &str = "repo-pr-detail-loading";
pub const LOCAL_REVIEW_CHECK_SELECTOR: &str = "local-review-check";
pub const LOCAL_REVIEW_META_SELECTOR: &str = "local-review-meta";
pub const LOCAL_REVIEW_REPORT_ID: &str = "local-review-report";
pub const LOCAL_REVIEW_TAB_COMMENTS_ID: &str = "local-review-tab-comments";
pub const LOCAL_REVIEW_TAB_AGENT_ID: &str = "local-review-tab-agent";
pub const LOCAL_REVIEW_TAB_CHECKS_ID: &str = "local-review-tab-checks";
pub const LOCAL_REVIEW_ADVANCE_ID: &str = "local-review-advance";
pub const LOCAL_REVIEW_RUN_CHECKS_ID: &str = "local-review-run-checks";
pub const LOCAL_REVIEW_MERGE_ID: &str = "local-review-merge";
pub const LOCAL_REVIEW_SQUASH_ID: &str = "local-review-squash";
pub const LOCAL_REVIEW_REVISE_ID: &str = "local-review-revise";
pub const LOCAL_REVIEW_CANCEL_AGENT_ID: &str = "local-review-cancel-agent";
pub const LOCAL_REVIEW_SEND_REPLY_ID: &str = "local-review-send-reply";
pub const LOCAL_REVIEW_SEND_AGENT_ID: &str = "local-review-send-agent";
pub const LOCAL_REVIEW_SEND_AGENT_SELECTOR: &str = "local-review-send-agent-dialog";
pub const LOCAL_REVIEW_SEND_AGENT_CANCEL_ID: &str = "local-review-send-agent-cancel";
pub const LOCAL_REVIEW_SEND_AGENT_CONFIRM_ID: &str = "local-review-send-agent-confirm";
pub const LOCAL_REVIEW_UNVERIFIED_PREFIX: &str = "local-review-unverified-";
pub const LOCAL_REVIEW_MERGE_CONFIRM_SELECTOR: &str = "local-review-merge-confirmation";
pub const LOCAL_REVIEW_MERGE_CONFIRM_ID: &str = "local-review-merge-confirm";
pub const LOCAL_REVIEW_MERGE_CANCEL_ID: &str = "local-review-merge-cancel";
pub const COMPARE_FILES_ID: &str = "compare-files";
pub const PR_PREVIEW_PANEL_SELECTOR: &str = "pr-preview-panel";
pub const PR_PREVIEW_OPEN_ID: &str = "pr-preview-open";
pub const PR_PREVIEW_APPROVE_ID: &str = "pr-preview-approve";
pub const PR_PREVIEW_ALLOW_HOSTS_ID: &str = "pr-preview-allow-hosts";
pub const PR_PREVIEW_EXPORT_ID: &str = "pr-preview-export";
pub const PR_PREVIEW_CONFIGURE_ID: &str = "pr-preview-configure";
pub const PR_PREVIEW_FORM_SELECTOR: &str = "pr-preview-form";
pub const PR_PREVIEW_FORM_START_ID: &str = "pr-preview-form-start";
pub const PR_PREVIEW_FORM_INSTALL_ID: &str = "pr-preview-form-install";
pub const PR_PREVIEW_FORM_PORT_ID: &str = "pr-preview-form-port";
pub const PR_PREVIEW_FORM_ENVIRONMENT_ID: &str = "pr-preview-form-environment";
pub const PR_PREVIEW_FORM_CANCEL_ID: &str = "pr-preview-form-cancel";
pub const PR_PREVIEW_FORM_SAVE_ID: &str = "pr-preview-form-save";
pub const PR_PREVIEW_START_ID: &str = "pr-preview-start";
pub const PR_PREVIEW_INSTALL_ID: &str = "pr-preview-install";
pub const PR_PREVIEW_STOP_ID: &str = "pr-preview-stop";
pub const PR_PREVIEW_REFRESH_ID: &str = "pr-preview-refresh";
pub const PR_PREVIEW_CLOSE_ID: &str = "pr-preview-close";
pub const PR_PREVIEW_CHECKOUT_ID: &str = "pr-preview-use-checkout";
pub const PR_PREVIEW_BROWSER_ID: &str = "pr-preview-open-browser";
pub const PR_PREVIEW_BASE_PANEL_SELECTOR: &str = "pr-preview-base-panel";
pub const PR_PREVIEW_BASE_SUFFIX: &str = "base";
pub const PR_PREVIEW_COMPARISON_SELECTOR: &str = "pr-preview-comparison";
pub const PR_PREVIEW_COMPARE_ID: &str = "pr-preview-compare";
pub const PR_PREVIEW_COMPARE_START_ID: &str = "pr-preview-compare-start";
pub const PR_PREVIEW_COMPARE_CLOSE_ID: &str = "pr-preview-compare-close";
pub const CI_PANEL_SELECTOR: &str = "ci-insights";
pub const CI_REFRESH_ID: &str = "ci-insights-refresh";
pub const CI_CHECK_SELECTOR: &str = "ci-insights-check";
pub const CI_SLOW_SELECTOR: &str = "ci-insights-slow";
pub const RELEASE_PANEL_SELECTOR: &str = "release-panel";
pub const RELEASE_CLOSE_ID: &str = "release-close";
pub const RELEASE_BUILD_ID: &str = "release-build";
pub const RELEASE_COPY_ID: &str = "release-copy";
pub const RELEASE_EXPORT_ID: &str = "release-export";
pub const RELEASE_SLUG_BREAKING: &str = "breaking";
pub const RELEASE_SLUG_GROUP: &str = "group";
const RELEASE_KEY_PREFIX: &str = "release-key-";
formatted_id!(release_key_id(section_slug: &str, oid: &str, key: &str) -> SharedString, "{RELEASE_KEY_PREFIX}{section_slug}-{oid}-{key}");
pub const RELEASE_NO_TAGS_SELECTOR: &str = "release-no-tags";
pub const RELEASE_EMPTY_SELECTOR: &str = "release-empty";
pub const RELEASE_SLUG_FROM: &str = "from";
pub const RELEASE_SLUG_TO: &str = "to";
const RELEASE_PICK_PREFIX: &str = "release-pick-";
formatted_id!(release_pick_id(end_slug: &str, index: usize) -> SharedString, "{RELEASE_PICK_PREFIX}{end_slug}-{index}");
pub const PURGE_PANEL_SELECTOR: &str = "history-purge-panel";
pub const PURGE_PANEL_SCROLL_ID: &str = "history-purge-scroll";
pub const PURGE_CLOSE_ID: &str = "history-purge-close";
pub const PURGE_PREVIEW_ID: &str = "history-purge-preview";
pub const PURGE_BACK_ID: &str = "history-purge-back";
pub const PURGE_RUN_ID: &str = "history-purge-run";
pub const PURGE_AUDIT_ID: &str = "history-purge-audit";
pub const PURGE_APPLY_ID: &str = "history-purge-apply";
pub const PURGE_LOAD_PREVIOUS_ID: &str = "history-purge-load-previous";
pub const PURGE_ALL_REFS_ID: &str = "history-purge-all-refs";
pub const PURGE_KEEP_EMPTY_ID: &str = "history-purge-keep-empty";
pub const PURGE_GITIGNORE_ID: &str = "history-purge-gitignore";
pub const PURGE_FINALIZE_CONFIRM_ID: &str = "history-purge-finalize-confirm";
pub const PURGE_SLUG_PATHS: &str = "paths";
pub const PURGE_SLUG_REFS: &str = "refs";
pub const PURGE_SLUG_SECRETS: &str = "secrets";
pub const PURGE_SLUG_CONFIRM: &str = "confirm";
pub const PURGE_SLUG_RESULT: &str = "result";
const PURGE_PREVIOUS_PREFIX: &str = "history-purge-previous-";
prefixed_id!(purge_field_id, PURGE_FIELD_PREFIX = "history-purge-field-", &str);
prefixed_id!(purge_blob_id, PURGE_BLOB_PREFIX = "history-purge-blob-", usize);
prefixed_id!(purge_undo_id, PURGE_UNDO_PREFIX = "history-purge-undo-", &str);
prefixed_id!(purge_finalize_id, PURGE_FINALIZE_PREFIX = "history-purge-finalize-", &str);
formatted_id!(purge_previous_slug(index: usize) -> String, "{PURGE_PREVIOUS_PREFIX}{index}");
formatted_id!(detail_hash_reveal_selector(sha: &str) -> String, "{DETAIL_HASH_REVEAL_PREFIX}{sha}");
formatted_id!(detail_hash_copy_selector(sha: &str) -> String, "{DETAIL_HASH_COPY_PREFIX}{sha}");

pub const COMMIT_CARD_ID: &str = "commit-card";
pub const BRANCH_CARD_ID: &str = "branch-card";
pub const COMMIT_CARD_PIN_SELECTOR: &str = "commit-card-pin";
pub const COMMIT_CARD_BODY_ID: &str = "commit-card-body";
pub const COMMIT_CARD_ROOT_SELECTOR: &str = "commit-card-root";
pub const COMMIT_CARD_ISSUE_OPEN_ID: &str = "commit-card-issue-open";
pub const COMMIT_CARD_ISSUE_SELECTOR: &str = "commit-card-issue";
pub const COMMIT_CARD_ISSUE_COPY_SELECTOR: &str = "commit-card-issue-copy";
const COMMIT_CARD_COPY_PREFIX: &str = "commit-card-copy-";
const COMMIT_CARD_REF_PREFIX: &str = "commit-card-ref-";

formatted_id!(commit_card_copy_selector(text: &str) -> String, "{COMMIT_CARD_COPY_PREFIX}{text}");
formatted_id!(commit_card_ref_selector(id: &str) -> String, "{COMMIT_CARD_REF_PREFIX}{id}");
const REF_FOLDER_PREFIX: &str = "ref-folder-";
const REMOTE_MENU_PREFIX: &str = "remote-menu-";
const REMOTE_FETCH_PREFIX: &str = "remote-fetch-";
const SUBTREE_PULL_PREFIX: &str = "subtree-pull-";
const STASH_APPLY_PREFIX: &str = "stash-apply-";
const STASH_POP_PREFIX: &str = "stash-pop-";
const STASH_DROP_PREFIX: &str = "stash-drop-";
const STASH_DROP_YES_PREFIX: &str = "stash-drop-yes-";
const STASH_DROP_CANCEL_PREFIX: &str = "stash-drop-cancel-";
pub const SIDEBAR_MORE_ID: &str = "sidebar-more";
pub const SIDEBAR_NAME_ID: &str = "sidebar-name";
pub const SIDEBAR_RAIL_SELECTOR: &str = "sidebar-rail";
pub const SIDEBAR_RAIL_HEAD_ID: &str = "sidebar-rail-head";
formatted_id!(ref_folder_selector => ref_folder_id(key: &str), "{REF_FOLDER_PREFIX}{key}");
formatted_id!(remote_menu_selector(remote: &str) -> String, "{REMOTE_MENU_PREFIX}{remote}");
formatted_id!(remote_fetch_selector => remote_fetch_id(remote: &str), "{REMOTE_FETCH_PREFIX}{remote}");
formatted_id!(subtree_pull_selector => subtree_pull_id(row: &str), "{SUBTREE_PULL_PREFIX}{row}");

pub fn stash_row_button_selector(action: StashRowAction, row: &str) -> String {
    let prefix = match action {
        StashRowAction::Apply => STASH_APPLY_PREFIX,
        StashRowAction::Pop => STASH_POP_PREFIX,
        StashRowAction::Drop => STASH_DROP_PREFIX,
    };
    format!("{prefix}{row}")
}
pub const STASH_DROP_DETAIL_ID: &str = "stash-drop-detail";

pub fn stash_drop_detail_id(row: &str) -> SharedString {
    SharedString::from(format!("{STASH_DROP_DETAIL_ID}-{row}"))
}

pub fn stash_drop_decision_selector(confirmed: bool, row: &str) -> String {
    let prefix = if confirmed { STASH_DROP_YES_PREFIX } else { STASH_DROP_CANCEL_PREFIX };
    format!("{prefix}{row}")
}
pub fn stash_drop_decision_id(confirmed: bool, row: &str) -> SharedString {
    SharedString::from(stash_drop_decision_selector(confirmed, row))
}
pub fn stash_row_button_id(action: StashRowAction, row: &str) -> SharedString {
    SharedString::from(stash_row_button_selector(action, row))
}

pub const SAVED_PANEL_SELECTOR: &str = "saved-panel";
pub const SAVED_NAMING_SELECTOR: &str = "saved-naming";
pub const SAVED_EDITOR_SELECTOR: &str = "saved-editor";
pub const SAVED_SAVE_CURRENT_ID: &str = "saved-save-current";
pub const SAVED_NEW_VIEW_ID: &str = "saved-new-view";
pub const SAVED_FILTER_NAME_ID: &str = "saved-filter-name";
pub const SAVED_NAMING_SUBMIT_ID: &str = "saved-naming-submit";
pub const SAVED_NAMING_CANCEL_ID: &str = "saved-naming-cancel";
pub const SAVED_VIEW_NAME_ID: &str = "saved-view-name";
pub const SAVED_RAW_ID: &str = "saved-raw";
pub const SAVED_MODE_BUILDER_ID: &str = "saved-mode-builder";
pub const SAVED_MODE_RAW_ID: &str = "saved-mode-raw";
pub const SAVED_MATCH_ALL_ID: &str = "saved-match-all";
pub const SAVED_MATCH_ANY_ID: &str = "saved-match-any";
pub const SAVED_ADD_CLAUSE_ID: &str = "saved-add-clause";
pub const SAVED_PREVIEW_ID: &str = "saved-preview";
pub const SAVED_EDITOR_SAVE_ID: &str = "saved-editor-save";
pub const SAVED_EDITOR_CANCEL_ID: &str = "saved-editor-cancel";
pub const SAVED_DELETE_CONFIRM_ID: &str = "saved-delete-confirm";
pub const SAVED_DELETE_CANCEL_ID: &str = "saved-delete-cancel";
pub const SAVED_DELETE_CONFIRM_SELECTOR: &str = "saved-delete-confirmation";
pub const SAVED_DELETE_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: SAVED_DELETE_CONFIRM_ID,
    cancel_id: SAVED_DELETE_CANCEL_ID,
    selector: SAVED_DELETE_CONFIRM_SELECTOR,
};

formatted_id!(saved_row_selector(kind: &str, id: &str) -> String, "saved-{kind}-{id}");
formatted_id!(saved_row_action_id(kind: &str, id: &str, label: &str) -> SharedString, "saved-{kind}-{id}-{label}");
formatted_id!(saved_invalid_clause_id(index: usize, part: &str) -> SharedString, "saved-invalid-{index}-{part}");

pub const SAVED_CLAUSE_FIELD_PART: &str = "field";
pub const SAVED_CLAUSE_NEGATE_PART: &str = "negate";
pub const SAVED_CLAUSE_VALUE_PART: &str = "value";
pub const SAVED_CLAUSE_REMOVE_PART: &str = "remove";

formatted_id!(saved_clause_id(index: usize, part: &str) -> SharedString, "saved-clause-{index}-{part}");
formatted_id!(saved_clause_option_id(index: usize, label: &str) -> SharedString, "saved-clause-{index}-option-{label}");

pub const RAIL_AGENTS_ID: &str = "rail-agents";
pub const AGENTS_VIEW_SELECTOR: &str = "agents-view";
pub const FLOW_SEARCH_ID: &str = "flow-search";
pub const FLOW_PAGE_BACK_ID: &str = "flow-page-back";
pub const FLOW_NEW_ID: &str = "flow-new";
pub const FLOW_OWN_NEW_ID: &str = "flow-own-new";
pub const FLOW_ARCHIVED_ID: &str = "flow-archived";
pub const FLOW_ARCHIVE_ID: &str = "flow-archive";
pub const FLOW_RESTORE_ID: &str = "flow-restore";
pub const FLOW_DUPLICATE_ID: &str = "flow-duplicate";
pub const FLOW_COPY_OWN_ID: &str = "flow-copy-own";
pub const FLOW_EDIT_ID: &str = "flow-edit";
pub const FLOW_VIEW_TEXT_ID: &str = "flow-view-text";
pub const FLOW_VERSION_HINT_ID: &str = "flow-version-hint";
pub const FLOW_ADD_STEP_ID: &str = "flow-add-step";
pub const FLOW_DUPLICATE_STEP_ID: &str = "flow-duplicate-step";
pub const FLOW_LIMITS_ID: &str = "flow-limits";
pub const FLOW_STEP_BACK_ID: &str = "flow-step-back";
pub const FLOW_ALL_RUNS_ID: &str = "flow-all-runs";
pub const FLOW_DETAILS_ID: &str = "flow-details";
pub const FLOW_RUNS_RUN_ID: &str = "flow-runs-run";
pub const FLOW_SIMULATE_HINT_ID: &str = "flow-simulate-hint";
pub const FLOW_RELEASE_PATH_HINT_ID: &str = "flow-release-path-hint";
pub const FLOW_ADD_HINT_ID: &str = "flow-add-hint";
pub const FLOW_WINDOW_APPLY_ID: &str = "flow-window-apply";
pub const FLOW_WINDOW_BODY_ID: &str = "flow-window-body";
pub const FLOW_WINDOW_CLOSE_ID: &str = "flow-window-close";
pub const RELEASE_HINT_ID: &str = "release-hint";
pub const FLOW_IMPORT_ID: &str = "flow-import";
pub const FLOW_NAME_ID: &str = "flow-new-name";
pub const FLOW_CREATE_ID: &str = "flow-create";
pub const FLOW_IMPORT_TEXT_ID: &str = "flow-import-text";
pub const FLOW_IMPORT_FILE_ID: &str = "flow-import-file";
pub const FLOW_IMPORT_SUBMIT_ID: &str = "flow-import-submit";
pub const FLOW_RAIL_SELECTOR: &str = "flow-rail";
pub const FLOW_PANEL_SELECTOR: &str = "flow-panel";
pub const FLOW_DIALOG_CANCEL_ID: &str = "flow-dialog-cancel";
pub const FLOW_DIALOG_SELECTOR: &str = "flow-dialog";
pub const FLOW_EMPTY_SELECTOR: &str = "flow-empty";
pub const FLOW_SELECTED_SELECTOR: &str = "flow-selected";
const FLOW_ROW_PREFIX: &str = "flow-row-";
const FLOW_ACTION_PREFIX: &str = "flow-action-";

pub const FLOW_LIST_ID: &str = "flow-list";

formatted_id!(flow_row_selector(id: &str) -> String, "{FLOW_ROW_PREFIX}{id}");
prefixed_id!(flow_step_id, FLOW_STEP_PREFIX = "flow-step-", &str);
formatted_id!(flow_node_label_id(selector: &str) -> SharedString, "{selector}-label");
formatted_id!(flow_action_id(id: &str, action: &str) -> SharedString, "{FLOW_ACTION_PREFIX}{action}-{id}");
pub const SWITCHER_SEARCH_ID: &str = "switcher-search";

pub const FLOW_RUN_ID: &str = "flow-run";
pub const FLOW_SAVE_DRAFT_ID: &str = "flow-save-draft";
pub const FLOW_SAVE_VERSION_ID: &str = "flow-save-version";
pub const FLOW_VALIDATE_ID: &str = "flow-validate";
pub const FLOW_DISCARD_ID: &str = "flow-discard";
pub const FLOW_DELETE_STEP_ID: &str = "flow-delete-step";
pub const FLOW_UNDO_ID: &str = "flow-undo";
pub const FLOW_REDO_ID: &str = "flow-redo";
pub const FLOW_AUTO_LAYOUT_ID: &str = "flow-auto-layout";
pub const FLOW_YAML_TOGGLE_ID: &str = "flow-yaml-toggle";
pub const FLOW_YAML_ID: &str = "flow-yaml";
pub const FLOW_YAML_APPLY_ID: &str = "flow-yaml-apply";
pub const FLOW_LABEL_ID: &str = "flow-step-label";
pub const FLOW_ROLE_ID: &str = "flow-step-role";
pub const FLOW_PROVIDER_ID: &str = "flow-step-provider";
pub const FLOW_STEPPER_CONCURRENCY_KEY: &str = "flow-concurrency";
pub const FLOW_STEPPER_ATTEMPTS_KEY: &str = "flow-attempts";
pub const FLOW_STEPPER_PARALLEL_KEY: &str = "flow-max-parallel";
pub const FLOW_STEPPER_STEPS_KEY: &str = "flow-max-steps";
const FLOW_PORT_PREFIX: &str = "flow-port-";

formatted_id!(flow_port_id(node: &str, outcome: &str) -> SharedString, "{FLOW_PORT_PREFIX}{node}-{outcome}");
pub const FLOW_TAB_DESIGNER_ID: &str = "flow-tab-designer";
pub const FLOW_WORKSPACE_SELECTOR: &str = "flow-workspace";
pub const FLOW_WORKSPACE_EMPTY_SELECTOR: &str = "flow-workspace-empty";
pub const FLOW_DESIGNER_SELECTOR: &str = "flow-designer";
pub const FLOW_RUN_DIALOG_SELECTOR: &str = "flow-run-dialog";
pub const FLOW_RUN_TITLE_ID: &str = "flow-run-title";
pub const FLOW_RUN_BRIEF_ID: &str = "flow-run-brief";
pub const FLOW_RUN_BRANCH_ID: &str = "flow-run-branch";
pub const FLOW_RUN_PLAN_ID: &str = "flow-run-plan";
pub const FLOW_RUN_START_ID: &str = "flow-run-start";
pub const FLOW_RUN_CANCEL_ID: &str = "flow-run-cancel";
pub const FLOW_RUN_REPOSITORY_ID: &str = "flow-run-repository";
pub const FLOW_TAB_RUNS_ID: &str = "flow-tab-runs";
pub const FLOW_TAB_SIMULATE_ID: &str = "flow-tab-simulate";
pub const FLOW_SIMULATE_RUN_ID: &str = "flow-simulate-run";
pub const FLOW_SIMULATE_PREVIOUS_ID: &str = "flow-simulate-previous";
pub const FLOW_SIMULATE_NEXT_ID: &str = "flow-simulate-next";

formatted_id!(flow_outcome_id(node_id: &str, outcome: &str) -> SharedString, "flow-simulate-outcome-{node_id}-{outcome}");
formatted_id!(flow_simulation_step_id(index: usize) -> SharedString, "flow-simulate-step-{index}");
pub const FLOW_RUNS_SELECTOR: &str = "flow-runs";
pub const FLOW_RUNS_REFRESH_ID: &str = "flow-runs-refresh";
pub const FLOW_RUNS_LIST_ID: &str = "flow-runs-list";
pub const FLOW_RUNS_EMPTY_SELECTOR: &str = "flow-runs-empty";
pub const FLOW_RUNS_DETAILS_SELECTOR: &str = "flow-runs-details";

prefixed_id!(flow_run_filter_id, FLOW_RUN_FILTER_PREFIX = "flow-runs-filter-", &str);
prefixed_id!(flow_run_row_id, FLOW_RUN_ROW_PREFIX = "flow-runs-row-", &str);
pub const IMAGE_SWIPE_SELECTOR: &str = "image-swipe";
pub const UASSET_COMPARE_SELECTOR: &str = "uasset-compare";
pub const UASSET_TABLE_SELECTOR: &str = "uasset-table";

pub const MULTIPLAN_PANEL_SELECTOR: &str = "multiplan-panel";
pub const MULTIPLAN_REPOSITORY_ACTION_ID: &str = "multiplan-repository-action";
pub const MULTIPLAN_ASK_ID: &str = "multiplan-ask";
pub const MULTIPLAN_ASK_SUBMIT_ID: &str = "multiplan-ask-submit";
pub const MULTIPLAN_ASK_PROMPT_ID: &str = "multiplan-ask-prompt";
pub const MULTIPLAN_ASK_OPTIONS_ID: &str = "multiplan-ask-options";
pub const MULTIPLAN_ANSWER_ID: &str = "answer";
pub const MULTIPLAN_REOPEN_ID: &str = "reopen";
pub const MULTIPLAN_ACCEPT_ID: &str = "accept";
pub const MULTIPLAN_DISMISS_ID: &str = "dismiss";
const MULTIPLAN_QUESTION_PREFIX: &str = "multiplan-question-";

pub const MULTIPLAN_NOTE_ID: &str = "note";

formatted_id!(multiplan_question_button_id(question: &str, action: &str) -> SharedString, "{MULTIPLAN_QUESTION_PREFIX}{question}-{action}");

pub const CONSTELLATION_CARD_PREFIX: &str = "constellation-card";

pub const CONSTELLATION_DIFF_PREFIX: &str = "constellation-diff";
pub const CONSTELLATION_TITLE_PREFIX: &str = "constellation-title";
pub const CONSTELLATION_OPEN_PREFIX: &str = "constellation-open";
pub const CONSTELLATION_REVIEWED_PREFIX: &str = "constellation-reviewed";

pub const CONSTELLATION_LOCATION_PREFIX: &str = "constellation-location";

formatted_id!(constellation_location_id(index: usize) -> SharedString, "{CONSTELLATION_LOCATION_PREFIX}-{index}");

pub const CONSTELLATION_RESIZE_PREFIXES: [&str; 3] =
    ["constellation-resize-right", "constellation-resize-bottom", "constellation-resize-corner"];
pub const CONSTELLATION_CODE_PREFIX: &str = "constellation-code";

formatted_id!(constellation_title_id(index: usize) -> SharedString, "{CONSTELLATION_TITLE_PREFIX}-{index}");
formatted_id!(constellation_card_id(index: usize) -> String, "{CONSTELLATION_CARD_PREFIX}-{index}");
formatted_id!(constellation_line_id(index: usize, line: usize) -> SharedString, "{CONSTELLATION_DIFF_PREFIX}-{index}-{line}");
formatted_id!(constellation_open_id(index: usize) -> SharedString, "{CONSTELLATION_OPEN_PREFIX}-{index}");
formatted_id!(constellation_reviewed_id(index: usize) -> SharedString, "{CONSTELLATION_REVIEWED_PREFIX}-{index}");
formatted_id!(feedback_kind_id(index: usize) -> SharedString, "{FEEDBACK_KIND_ID_PREFIX}-{index}");
formatted_id!(feedback_remove_id(index: usize) -> SharedString, "{FEEDBACK_REMOVE_ID_PREFIX}-{index}");

pub const AGENT_RUNS_LIST_ID: &str = "agent-runs-list";
pub const AGENT_RUNS_LIST_SELECTOR: &str = "agent-runs-list";
pub const AGENT_RUNS_EMPTY_SELECTOR: &str = "agent-runs-empty";
pub const AGENT_RUN_INSPECTOR_SELECTOR: &str = "agent-run-inspector";
pub const AGENT_RUN_INSPECTOR_ID: &str = "agent-run-inspector-scroll";
pub const AGENT_RUN_MISSING_SELECTOR: &str = "agent-run-missing";
pub const AGENT_RUN_ARTIFACT_LOAD_MORE_ID: &str = "agent-run-artifact-load-more";
pub const AGENT_RUN_HISTORY_LOAD_MORE_ID: &str = "agent-run-history-load-more";
pub const AGENT_RUN_OPEN_WORKTREE_ID: &str = "agent-run-open-worktree";
pub const AGENT_RUN_OPEN_TERMINAL_ID: &str = "agent-run-open-terminal";
pub const AGENT_RUN_CHANGE_AGENT_ACCESS_ID: &str = "agent-run-change-agent-access";

prefixed_id!(agent_run_artifact_id, AGENT_RUN_ARTIFACT_PREFIX = "agent-run-artifact-", &str);

prefixed_id!(
    agent_tool_call_allow_id,
    AGENT_TOOL_CALL_ALLOW_PREFIX = "agent-tool-call-allow-",
    &str
);
prefixed_id!(agent_tool_call_deny_id, AGENT_TOOL_CALL_DENY_PREFIX = "agent-tool-call-deny-", &str);
pub const AGENT_RUN_CONSOLE_ID: &str = "agent-run-console";
pub const AGENT_RUN_CONSOLE_SELECTOR: &str = "agent-run-console";
pub const AGENT_RUN_FOLLOW_ID: &str = "agent-run-follow";
pub const AGENT_RUN_LOG_COPY_ID: &str = "agent-run-log-copy";
pub const AGENT_RUN_LOG_WRAP_ID: &str = "agent-run-log-wrap";
pub const AGENT_MODE_FLOWS_ID: &str = "agent-mode-flows";
pub const AGENT_RUNS_NEW_ID: &str = "agent-runs-new";
prefixed_id!(
    agent_new_run_repository_id,
    AGENT_NEW_RUN_REPOSITORY_PREFIX = "agent-new-run-repository-",
    usize
);
pub const AGENT_SETUP_REOPEN_ID: &str = "agent-setup-reopen";
pub const AGENT_SETUP_CHECK_ID: &str = "agent-setup-check";
pub const AGENT_SETUP_PROVIDERS_ID: &str = "agent-setup-providers";
pub const AGENT_SETUP_IMAGE_ID: &str = "agent-setup-image";
pub const AGENT_SETUP_LAYERS_ID: &str = "agent-setup-layers";
pub const AGENT_SETUP_CODEX_ID: &str = "agent-setup-install-codex";
pub const AGENT_SETUP_CLAUDE_ID: &str = "agent-setup-install-claude";
pub const AGENT_SETUP_SELECTOR: &str = "agent-setup";
pub const SETTINGS_AGENT_SETUP_ID: &str = "settings-agent-setup";
pub const AGENT_TASK_DIALOG_SELECTOR: &str = "agent-task-dialog";
pub const AGENT_TASK_DIALOG_BODY_ID: &str = "agent-task-dialog-body";
pub const AGENT_TASK_TITLE_ID: &str = "agent-task-title";
pub const AGENT_TASK_INSTRUCTIONS_ID: &str = "agent-task-instructions";
pub const AGENT_TASK_BRANCH_ID: &str = "agent-task-branch";
pub const AGENT_TASK_BASE_PICK_ID: &str = "agent-task-base-pick";
pub const AGENT_TASK_HEAD_PICK_ID: &str = "agent-task-head-pick";
pub const AGENT_TASK_BASE_ID: &str = "agent-task-base";
pub const AGENT_TASK_BASE_BRANCH_ID: &str = "agent-task-base-branch";
pub const AGENT_TASK_ACCOUNT_ID: &str = "agent-task-account";
pub const AGENT_TASK_HEAD_ID: &str = "agent-task-head";
pub const AGENT_TASK_START_ID: &str = "agent-task-start";
pub const AGENT_TASK_BASE_CLEAR_ID: &str = "agent-task-base-clear";
pub const AGENT_TASK_CANCEL_ID: &str = "agent-task-cancel";
pub const AGENT_ACCESS_MODAL_BODY_ID: &str = "agent-access-modal-body";
pub const AGENT_ACCESS_MODAL_CANCEL_ID: &str = "agent-access-modal-cancel";
pub const AGENT_ACCESS_MODAL_CONFIRM_ID: &str = "agent-access-modal-confirm";
pub const AGENT_ACCESS_CHOICE_MODAL_SELECTOR: &str = "agent-access-choice-modal";
pub const AGENT_ACCESS_FORK_MODAL_SELECTOR: &str = "agent-access-fork-modal";
pub const AGENT_ACCESS_NOT_ALLOWED_ID: &str = "agent-access-choice-not-allowed";
pub const AGENT_ACCESS_ON_THIS_COMPUTER_ID: &str = "agent-access-choice-host";
pub const AGENT_ACCESS_IN_MICRO_VM_ID: &str = "agent-access-choice-microvm";
pub const ACCOUNT_PREFERENCE_MODAL_SELECTOR: &str = "account-preference-modal";
pub const ACCOUNT_PREFERENCE_SUBSCRIPTION_FIRST_ID: &str = "account-preference-subscription-first";
pub const ACCOUNT_PREFERENCE_SUBSCRIPTION_ONLY_ID: &str = "account-preference-subscription-only";
pub const ACCOUNT_PREFERENCE_KEY_FIRST_ID: &str = "account-preference-key-first";
pub const ACCOUNT_PREFERENCE_ALLOW_ID: &str = "account-preference-allow";
pub const ACCOUNT_PREFERENCE_DENY_ID: &str = "account-preference-deny";
pub const AGENT_RUN_CONFIRM_ID: &str = "agent-run-confirm";
pub const AGENT_RUN_CONFIRM_CANCEL_ID: &str = "agent-run-confirm-cancel";
pub const AGENT_RUN_CONFIRM_SELECTOR: &str = "agent-run-confirmation";
pub const AGENT_RUN_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: AGENT_RUN_CONFIRM_ID,
    cancel_id: AGENT_RUN_CONFIRM_CANCEL_ID,
    selector: AGENT_RUN_CONFIRM_SELECTOR,
};
pub const AGENT_ENV_PANEL_SELECTOR: &str = "agent-environment-panel";
pub const AGENT_ENV_REFRESH_ID: &str = "agent-environment-refresh";
pub const AGENT_ENV_REBUILD_ID: &str = "agent-environment-rebuild";
pub const AGENT_ENV_PRUNE_ID: &str = "agent-environment-prune";
pub const AGENT_ENV_APPROVE_ID: &str = "agent-environment-approve";
pub const AGENT_ENV_APPROVAL: ConfirmationIds = ConfirmationIds {
    confirm_id: "agent-environment-approve-confirm",
    cancel_id: "agent-environment-approve-cancel",
    selector: "agent-environment-approval",
};
pub const AGENT_POOL_PANEL_SELECTOR: &str = "agent-pool-panel";
pub const AGENT_ENV_SNAPSHOT_ID: &str = "agent-env-snapshot";
pub const AGENT_ENV_CACHE_ID: &str = "agent-env-cache";
pub const AGENT_ENV_HOSTS_ID: &str = "agent-env-hosts";
pub const AGENT_POOL_CONCURRENCY_ID: &str = "agent-pool-concurrency";
pub const AGENT_SETUP_DENIED_ID: &str = "agent-setup-denied";

pub fn agent_setup_step_id(number: usize) -> gpui::SharedString {
    format!("agent-setup-step-{number}").into()
}

pub const AGENT_POOL_SETTINGS_ID: &str = "agent-pool-settings";
pub const FLOW_DECISION_CONFIRM_ID: &str = "flow-decision-confirm";
pub const FLOW_DECISION_CONFIRM_CANCEL_ID: &str = "flow-decision-confirm-cancel";
pub const FLOW_DECISION_CONFIRM_SELECTOR: &str = "flow-decision-confirmation";
pub const FLOW_DECISION_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: FLOW_DECISION_CONFIRM_ID,
    cancel_id: FLOW_DECISION_CONFIRM_CANCEL_ID,
    selector: FLOW_DECISION_CONFIRM_SELECTOR,
};
pub const FLOW_DISCARD_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: "flow-discard-confirm",
    cancel_id: "flow-discard-cancel",
    selector: "flow-discard-confirmation",
};
pub const AGENT_RUNS_SEARCH_ID: &str = "agent-runs-search";
pub const AGENT_RUNS_NO_MATCHES_SELECTOR: &str = "agent-runs-no-matches";
pub const AGENT_BUS_PANEL_SELECTOR: &str = "agent-bus-panel";
pub const AGENT_BUS_UNAVAILABLE_SELECTOR: &str = "agent-bus-unavailable";
pub const AGENT_BUS_STEER_SEND_ID: &str = "agent-bus-steer-send";
pub const AGENT_BUS_HELD_MORE_ID: &str = "agent-bus-held-more";
pub const AGENT_BUS_ALL_THREADS_ID: &str = "agent-bus-all-threads";
pub const AGENT_BUS_OLDER_ID: &str = "agent-bus-older";
pub const AGENT_TOOLING_CALL_PREFIX: &str = "agent-tooling-call";
pub const AGENT_TOOLING_PANEL_SELECTOR: &str = "agent-tooling-panel";
pub const AGENT_TOOLING_PREVIEW_ID: &str = "agent-tooling-preview";
pub const AGENT_TOOLING_REFRESH_ID: &str = "agent-tooling-refresh";
pub const AGENT_TOOLING_APPROVE_ID: &str = "agent-tooling-approve";
pub const AGENT_TOOLING_TAKE_BACK_REPOSITORY_ID: &str = "agent-tooling-take-back-repository";
pub const AGENT_TOOLING_SAVED_LIST_ID: &str = "agent-tooling-saved-list";
pub const AGENT_TOOLING_TAKE_BACK_ALL_ID: &str = "agent-tooling-take-back-all";
pub const AGENT_TOOLING_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: "agent-tooling-confirm",
    cancel_id: "agent-tooling-confirm-cancel",
    selector: "agent-tooling-confirmation",
};
const AGENT_CHANNEL_MODE_PREFIX: &str = "agent-bus-mode-";

formatted_id!(agent_bus_mode_id(principal: &str, mode: &str) -> SharedString, "{AGENT_CHANNEL_MODE_PREFIX}{mode}-{principal}");
prefixed_id!(agent_changed_file_id, AGENT_CHANGED_FILE_PREFIX = "agent-changed-file-", usize);
prefixed_id!(agent_bus_release_id, AGENT_CHANNEL_RELEASE_PREFIX = "agent-bus-release-", &str);
prefixed_id!(agent_tooling_scope_id, AGENT_TOOLING_SCOPE_PREFIX = "agent-tooling-scope-", &str);
prefixed_id!(agent_tooling_tool_id, AGENT_TOOLING_TOOL_PREFIX = "agent-tooling-tool-", &str);
prefixed_id!(
    agent_tooling_take_back_id,
    AGENT_TOOLING_TAKE_BACK_PREFIX = "agent-tooling-take-back-",
    &str
);
prefixed_id!(agent_tooling_server_id, AGENT_TOOLING_SERVER_PREFIX = "agent-tooling-server-", &str);
pub const AGENT_RUNS_RAIL_EMPTY_SELECTOR: &str = "agent-runs-rail-empty";
pub const AGENT_RUN_OPEN_FLOW_ID: &str = "agent-run-open-flow";
pub const AGENT_RUN_EARLIER_ID: &str = "agent-run-open-earlier";
pub const AGENT_RUN_COPY_ID: &str = "agent-run-copy-id";
pub const AGENT_RUN_COPY_REPOSITORY_ID: &str = "agent-run-copy-repository";
pub const AGENT_RUN_COPY_WORKTREE_ID: &str = "agent-run-copy-worktree";
pub const AGENT_RUN_REPOSITORY_ID: &str = "agent-run-repository";

pub const AGENT_RUN_GROUP_PREFIX: &str = "agent-run-group-";
const AGENT_RUN_TOOLBAR_PREFIX: &str = "agent-run-toolbar-";
const AGENT_RUN_CONSOLE_TAB_PREFIX: &str = "agent-run-console-tab-";
const FLOW_DECISION_PREFIX: &str = "flow-decision-";

prefixed_id!(agent_run_row_id, AGENT_RUN_ROW_PREFIX = "agent-run-row-", &AgentRunId);
prefixed_id!(agent_run_answer_id, AGENT_RUN_ANSWER_PREFIX = "agent-run-answer-", &AgentRunId);
formatted_id!(agent_run_toolbar_id(run_id: &AgentRunId, control: RunControl) -> SharedString, "{AGENT_RUN_TOOLBAR_PREFIX}{}-{run_id}", control.slug());
pub const AGENT_TASK_ROLE_KEY: &str = "agent-task-role";
prefixed_id!(agent_task_kind_id, AGENT_TASK_KIND_PREFIX = "agent-task-kind-", &str);
formatted_id!(agent_run_console_tab_id(tab: ConsoleTab) -> SharedString, "{AGENT_RUN_CONSOLE_TAB_PREFIX}{}", tab.slug());

pub fn flow_decision_id(execution_id: &str, decision: FlowDecision) -> SharedString {
    let slug = match decision {
        FlowDecision::Approve => "approve",
        FlowDecision::Reject => "reject",
        FlowDecision::Resume => "resume",
        FlowDecision::Stop => "stop",
    };
    SharedString::from(format!("{FLOW_DECISION_PREFIX}{slug}-{execution_id}"))
}
pub const FLOW_RUN_ISOLATION_ID: &str = "flow-run-isolation";
pub const REVISION_BROWSER_MODAL_SELECTOR: &str = "revision-browser-modal";
pub const REVISION_BROWSER_EMPTY_SELECTOR: &str = "revision-browser-empty";
pub const REVISION_BROWSER_MENU_ID: &str = "history-revision-browser-menu";
pub const REVISION_BROWSER_CLOSE_ID: &str = "revision-browser-close";
pub const REVISION_BROWSER_BACK_ID: &str = "revision-browser-back";
pub const REVISION_BROWSER_FIND_ID: &str = "revision-browser-find";
pub const REVISION_BROWSER_SEARCH_ID: &str = "revision-browser-search";
pub const REVISION_BROWSER_LIST_ID: &str = "revision-browser-list";
pub const REVISION_BROWSER_FILE_ID: &str = "revision-browser-file";
prefixed_id!(revision_browser_row_id, REVISION_BROWSER_ROW_PREFIX = "revision-browser-row-", usize);
pub const BRANCH_REVIEW_PANEL_SELECTOR: &str = "branch-review-panel";
pub const BRANCH_REVIEW_BRANCH_ID: &str = "branch-review-field-branch";
pub const BRANCH_REVIEW_CLOSE_ID: &str = "branch-review-close";
pub const BRANCH_REVIEW_LOAD_ID: &str = "branch-review-load";
pub const BRANCH_REVIEW_OPEN_THREAD_ID: &str = "branch-review-open-thread";
pub const BRANCH_REVIEW_REPLY_ID: &str = "branch-review-reply";
pub const BRANCH_REVIEW_SLUG_BRANCH: &str = "branch";
pub const BRANCH_REVIEW_SLUG_PATH: &str = "path";
pub const BRANCH_REVIEW_SLUG_LINE: &str = "line";
pub const BRANCH_REVIEW_SLUG_BODY: &str = "body";
prefixed_id!(branch_review_field_id, BRANCH_REVIEW_FIELD_PREFIX = "branch-review-field-", &str);
prefixed_id!(
    branch_review_verdict_id,
    BRANCH_REVIEW_VERDICT_PREFIX = "branch-review-verdict-",
    &str
);
pub const PR_DEFER_PROMPT_SELECTOR: &str = "pull-request-defer-prompt";
pub const PR_DEFER_INPUT_ID: &str = "pull-request-defer-input";
pub const PR_DEFER_SUBMIT_ID: &str = "pull-request-defer-submit";
pub const PR_DEFER_CANCEL_ID: &str = "pull-request-defer-cancel";
pub const PR_DEFERRED_TOGGLE_ID: &str = "pull-request-deferred-toggle";
const PR_DEFER_PRESET_PREFIX: &str = "pull-request-defer-preset-";

formatted_id!(pr_defer_preset_id(minutes: u64) -> String, "{PR_DEFER_PRESET_PREFIX}{minutes}");

pub const HOVERCARD_FOOTER_SELECTOR: &str = "hovercard-footer";
pub const ISSUE_RICH_CONTENT_SELECTOR: &str = "issue-rich-content";
pub const ISSUE_SUBTASKS_SELECTOR: &str = "issue-subtasks";
pub const ISSUE_PARTIAL_SELECTOR: &str = "issue-partial";
pub const ISSUE_CARD_SECTIONS_SELECTOR: &str = "issue-card-sections";

pub const SECRET_SAVE_SELECTOR: &str = "secret-save";
pub const SECRET_SAVE_TITLE_ID: &str = "secret-save-title";
pub const SECRET_SAVE_ACCOUNT_ID: &str = "secret-save-account";
pub const SECRET_SAVE_VAULT_ID: &str = "secret-save-vault";
pub const SECRET_SAVE_CANCEL_ID: &str = "secret-save-cancel";
pub const SECRET_SAVE_SUBMIT_ID: &str = "secret-save-submit";

pub const SPACE_DIALOG_SELECTOR: &str = "space-dialog";
pub const SPACE_DIALOG_CANCEL_ID: &str = "space-dialog-cancel";
pub const SPACE_DIALOG_SUBMIT_ID: &str = "space-dialog-submit";
pub const SPACE_DIALOG_CONFIRM_ID: &str = "space-dialog-confirm";
pub const SPACE_FINGERPRINT_SELECTOR: &str = "space-fingerprint";
pub const SPACE_DIALOG_CODE_ID: &str = "space-dialog-code";

formatted_id!(space_control_id(control: &str, target: &str) -> SharedString, "space-{control}-{target}");

pub const CONTEXT_REVERT_INSTEAD_ID: &str = "context-menu-revert-instead";
pub const REWRITE_WARNING_SUFFIX: &str = "rewrite-warning";

pub fn companion_permission_id(capability: CompanionCapability) -> String {
    format!("companion-permission-{capability:?}")
}

pub fn companion_group_id(group: impl Debug) -> String {
    format!("companion-group-{group:?}")
}

pub const REPOSITORY_UNDO_ID: &str = "repository-undo";
pub const REPOSITORY_REDO_ID: &str = "repository-redo";
pub const GIT_UNDO_MODAL_SELECTOR: &str = "git-undo-modal";
pub const GIT_UNDO_CONFIRM_ID: &str = "git-undo-confirm";
pub const GIT_UNDO_CANCEL_ID: &str = "git-undo-cancel";
pub const GIT_UNDO_REMOTES_ID: &str = "git-undo-remotes";

pub fn pr_bucket_more_id(bucket: shared_types::pull_request_inbox::PrInboxBucket) -> SharedString {
    match bucket {
        shared_types::pull_request_inbox::PrInboxBucket::Authored => "pr-authored-more".into(),
        shared_types::pull_request_inbox::PrInboxBucket::ReviewRequested => {
            "pr-requested-more".into()
        }
    }
}

pub const PR_PREVIEW_DETAILS_ID: &str = "pr-preview-details";
pub const PR_PREVIEW_MODAL_ID: &str = "pr-preview-modal";
pub const PR_PREVIEW_MODAL_SCROLL_ID: &str = "pr-preview-modal-scroll";
pub const PR_PREVIEW_MODAL_CLOSE_ID: &str = "pr-preview-modal-close";

pub const PR_PREVIEW_COMPARISON_SCROLL_ID: &str = "pr-preview-comparison-scroll";

pub const LFS_CONSENT_SELECTOR: &str = "lfs-consent";
pub const LFS_CONSENT_BODY_ID: &str = "lfs-consent-body";
pub const LFS_CONSENT_CANCEL_ID: &str = "lfs-consent-cancel";

pub const LFS_CONSENT_ACCEPT_ID: &str = "lfs-consent-accept";

pub const CI_OPEN_ID: &str = "ci-open";
pub const CI_RUNS_PANEL_SELECTOR: &str = "ci-panel";
pub const CI_LIST_ID: &str = "ci-run-list";
pub const CI_RUN_PREFIX: &str = "ci-run";
pub const CI_APPLY_ID: &str = "ci-apply";
pub const CI_CLEAR_ID: &str = "ci-clear";
pub const CI_START_ID: &str = "ci-start";
pub const CI_MORE_ID: &str = "ci-more";
pub const CI_BRANCH_ID: &str = "ci-filter-branch";
pub const CI_WORKFLOW_ID: &str = "ci-filter-workflow";
pub const CI_COMMIT_ID: &str = "ci-filter-commit";
pub const CI_STATE_PREFIX: &str = "ci-filter-state";
pub const CI_RERUN_ALL_ID: &str = "ci-rerun-all";
pub const CI_RERUN_FAILED_ID: &str = "ci-rerun-failed";
pub const CI_CANCEL_RUN_ID: &str = "ci-cancel-run";
pub const CI_SHOW_COMMIT_ID: &str = "ci-show-commit";
pub const CI_OPEN_RUN_ID: &str = "ci-open-run";
pub const CI_CLOSE_RUN_ID: &str = "ci-close-run";
pub const CI_OPEN_LOG_ID: &str = "ci-open-log";
pub const CI_GRAPH_SELECTOR: &str = "ci-job-graph";
pub const CI_JOB_PREFIX: &str = "ci-job";
pub const CI_JOB_DETAIL_ID: &str = "ci-job-detail";
pub const CI_JOBS_ID: &str = "ci-jobs";
pub const CI_EMPTY_SELECTOR: &str = "ci-empty";
pub const CI_DIALOG_SELECTOR: &str = "ci-start-dialog";
pub const CI_DIALOG_BODY_ID: &str = "ci-start-dialog-body";
pub const CI_REFERENCE_ID: &str = "ci-start-reference";
pub const CI_LOAD_WORKFLOWS_ID: &str = "ci-start-load";
pub const CI_WORKFLOW_PREFIX: &str = "ci-start-workflow";
pub const CI_INPUT_PREFIX: &str = "ci-start-input";
pub const CI_CHOICE_PREFIX: &str = "ci-start-choice";
pub const CI_SUBMIT_ID: &str = "ci-start-submit";
pub const CI_DIALOG_CLOSE_ID: &str = "ci-start-close";
pub const CI_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: "ci-confirm",
    cancel_id: "ci-confirm-cancel",
    selector: "ci-confirmation",
};

pub const TERMINAL_KEY_CONTEXT: &str = "Terminal TextField TabOwner";
pub const TERMINAL_TAB_BAR_SELECTOR: &str = "terminal-tab-bar";
pub const TERMINAL_NEW_TAB_ID: &str = "terminal-new-tab";
pub const TERMINAL_SEARCH_TOGGLE_ID: &str = "terminal-search-toggle";
pub const TERMINAL_SEARCH_BAR_SELECTOR: &str = "terminal-search-bar";
pub const TERMINAL_SEARCH_INPUT_ID: &str = "terminal-search-input";
pub const TERMINAL_SEARCH_NEXT_ID: &str = "terminal-search-next";
pub const TERMINAL_SEARCH_PREVIOUS_ID: &str = "terminal-search-previous";
pub const TERMINAL_SEARCH_CLOSE_ID: &str = "terminal-search-close";

pub const TERMINAL_CLOSE_TAB_CONFIRM_ID: &str = "terminal-close-tab-confirm";
pub const TERMINAL_CLOSE_TAB_CANCEL_ID: &str = "terminal-close-tab-cancel";
pub const TERMINAL_CLOSE_TAB_SELECTOR: &str = "terminal-close-tab";
pub const TERMINAL_CLOSE_TAB_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: TERMINAL_CLOSE_TAB_CONFIRM_ID,
    cancel_id: TERMINAL_CLOSE_TAB_CANCEL_ID,
    selector: TERMINAL_CLOSE_TAB_SELECTOR,
};

pub const TERMINAL_PASTE_CONFIRM_ID: &str = "terminal-paste-confirm";
pub const TERMINAL_PASTE_CANCEL_ID: &str = "terminal-paste-cancel";
pub const TERMINAL_PASTE_SELECTOR: &str = "terminal-paste-confirm-modal";
pub const TERMINAL_PASTE_KEYS_ID: &str = "terminal-paste-keys";
pub const TERMINAL_PASTE_LIST_ID: &str = "terminal-paste-list";

formatted_id!(terminal_footer_tab_count_id(count: usize) -> String, "terminal-footer-tab-count-{count}");
formatted_id!(terminal_tab_id(tab: TerminalTabId) -> SharedString, "terminal-tab-{tab}");
formatted_id!(terminal_tab_close_id(tab: TerminalTabId) -> SharedString, "terminal-tab-close-{tab}");
formatted_id!(terminal_tab_rename_input_id(tab: TerminalTabId) -> SharedString, "terminal-tab-rename-{tab}");
formatted_id!(terminal_tab_rename_button_id(tab: TerminalTabId) -> SharedString, "terminal-tab-rename-button-{tab}");
formatted_id!(terminal_tab_rename_commit_id(tab: TerminalTabId) -> SharedString, "terminal-tab-rename-commit-{tab}");
formatted_id!(terminal_tab_rename_cancel_id(tab: TerminalTabId) -> SharedString, "terminal-tab-rename-cancel-{tab}");
formatted_id!(terminal_surface_id(tab: TerminalTabId) -> SharedString, "terminal-surface-{tab}");
formatted_id!(terminal_surface_content_id(tab: TerminalTabId) -> SharedString, "terminal-surface-content-{tab}");
formatted_id!(terminal_restart_id(tab: TerminalTabId) -> SharedString, "terminal-restart-{tab}");

pub const TERMINAL_PANEL_SELECTOR: &str = "terminal-panel";
pub const TERMINAL_FOOTER_TOGGLE_ID: &str = "terminal-footer-toggle";
pub const TERMINAL_RESIZE_HANDLE_ID: &str = "terminal-resize-handle";

pub const TERMINAL_TAB_LIST_ID: &str = "terminal-tab-list";
pub const TERMINAL_QUIT_CONFIRM_ID: &str = "terminal-quit-confirm";
pub const TERMINAL_QUIT_CANCEL_ID: &str = "terminal-quit-cancel";
pub const TERMINAL_QUIT_SELECTOR: &str = "terminal-quit-confirm";
pub const TERMINAL_QUIT_CONFIRMATION: ConfirmationIds = ConfirmationIds {
    confirm_id: TERMINAL_QUIT_CONFIRM_ID,
    cancel_id: TERMINAL_QUIT_CANCEL_ID,
    selector: TERMINAL_QUIT_SELECTOR,
};

pub const COMPARE_BASIS_ID: &str = "compare-basis";
pub const COMMIT_FILTER_SCOPE_ID: &str = "find-scope-filter";
pub const CONTEXT_SIGN_TAG_ID: &str = "context-sign-tag";
pub const RELEASE_DIALOG_SELECTOR: &str = "release-dialog";
pub const RELEASE_BODY_ID: &str = "release-body";
pub const RELEASE_TAG_ID: &str = "release-tag";
pub const RELEASE_PREVIEW_ID: &str = "release-preview";
pub const RELEASE_CANCEL_ID: &str = "release-cancel";
pub const RELEASE_APPROVE_ID: &str = "release-approve";
pub const RELEASE_CONTINUE_ID: &str = "release-continue";
pub const RELEASE_STOP_ID: &str = "release-stop";
pub const RELEASE_STOP_BACK_ID: &str = "release-stop-back";
pub const RELEASE_STOP_CONFIRM_ID: &str = "release-stop-confirm";
pub const RELEASE_STOP_PUT_BACK_ID: &str = "release-stop-put-back";
pub const RELEASE_RESOLVE_ID: &str = "release-resolve";
pub const RELEASE_PULL_REQUEST_ID: &str = "release-pull-request";
pub const FLOW_STEP_EDIT_ID: &str = "flow-step-edit";

pub const COMPOSER_SPLIT_ID: &str = "composer-split";
pub const SPLIT_MODAL_SELECTOR: &str = "split-modal";
pub const SPLIT_EMPTY_SELECTOR: &str = "split-empty";
pub const SPLIT_CLOSE_ID: &str = "split-close";
pub const SPLIT_CANCEL_ID: &str = "split-cancel";
pub const SPLIT_CREATE_ID: &str = "split-create";
pub const SPLIT_ADD_ID: &str = "split-add";
pub const SPLIT_SUGGEST_ID: &str = "split-suggest";
pub const SPLIT_SUGGEST_UNDO_ID: &str = "split-suggest-undo";
pub const SPLIT_LIST_ID: &str = "split-list";
pub const SPLIT_REST_MOVE_ID: &str = "split-rest-move";
pub const SPLIT_ACTION_MOVE: &str = "move";
pub const SPLIT_ACTION_BODY: &str = "body";
pub const SPLIT_ACTION_UP: &str = "up";
pub const SPLIT_ACTION_DOWN: &str = "down";
pub const SPLIT_ACTION_JOIN: &str = "join";
pub const SPLIT_ACTION_REMOVE: &str = "remove";
formatted_id!(split_block_id(number: u32) -> SharedString, "split-block-{number}");
formatted_id!(split_message_id(key: u64) -> SharedString, "split-message-{key}");
formatted_id!(split_body_id(key: u64) -> SharedString, "split-body-{key}");
formatted_id!(split_action_id(key: u64, slug: &str) -> SharedString, "split-{key}-{slug}");

pub fn review_commit_id(index: usize) -> SharedString {
    SharedString::from(format!("review-commit-{index}"))
}

pub fn info_card_id(hint: &str) -> SharedString {
    SharedString::from(format!("{hint}-card"))
}

pub fn info_hint_id(key: &str) -> SharedString {
    SharedString::from(format!("{key}-about"))
}

pub const AGENT_WINDOW_SELECTOR: &str = "agent-window";
pub const AGENT_WINDOW_CLOSE_ID: &str = "agent-window-close";
pub const AGENT_WINDOW_BODY_ID: &str = "agent-window-body";
pub const AGENT_PAGE_FACTS_ID: &str = "agent-page-facts";
pub const AGENT_PAGE_DETAILS_ID: &str = "agent-page-details";
pub const AGENT_CHANGES_OPEN_ID: &str = "agent-changes-open";
pub const AGENT_LOG_FILES_ID: &str = "agent-log-files";
pub const AGENT_PAGE_MESSAGES_ID: &str = "agent-page-messages";
pub const AGENT_PAGE_LOG_ID: &str = "agent-page-log";
pub const AGENT_PAGE_REFUSED_ID: &str = "agent-page-refused";
pub const AGENT_RUN_USER_LAYER_ID: &str = "agent-run-user-layer";
pub const AGENT_PAGE_REASON_LOG_ID: &str = "agent-page-reason-log";
pub const AGENT_USAGE_MORE_ID: &str = "agent-usage-more";
pub const AGENT_USAGE_HINT_ID: &str = "agent-usage-hint";
pub const AGENT_WORKTREE_ROW_PREFIX: &str = "agent-worktree-row-";
pub const AGENT_SETUP_LAYER_HINT_ID: &str = "agent-setup-layer-hint";
pub const AGENT_SETUP_HINT_ID: &str = "agent-setup-hint";
