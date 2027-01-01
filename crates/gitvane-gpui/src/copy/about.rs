use super::{
    ABOUT_MENU_AUTOMATIC, ABOUT_MENU_CONCURRENCY, ABOUT_MENU_COPY, ABOUT_MENU_DOWNLOAD_ANTIGRAVITY,
    ABOUT_MENU_ENABLE, ABOUT_MENU_LIMIT, ABOUT_MENU_OPEN_LINK, ABOUT_MENU_ORDER, ABOUT_MENU_REMOVE,
    ABOUT_MENU_RENAME, ABOUT_MENU_REPLACE_KEY, ABOUT_MENU_SIGN_IN, ABOUT_MENU_SIGN_OUT,
    ABOUT_MENU_TERMS, ABOUT_MENU_TEST_KEY, ABOUT_ROW_MODEL_ACCOUNT,
};

use shared_errors::{CredentialStoreUnavailableReason, MicroVmRefusal, NotificationRejection};
use shared_types::companion::CompanionCapability;
use shared_types::settings_id::SettingId;
use workspace_runtime::signing_rows::SigningKey;
use workspace_runtime::tool_permissions::ToolGroup;

use crate::model::{
    AccountField, AiHelpFormField, IntegrationKind, LayerField, ManagedCommand, ManagedPage,
    ModelField,
};

pub type About = [::texts::Text; 3];

const OFF: ::texts::Text = super::COMMON_OFF_BY_DEFAULT;
const ON: ::texts::Text = super::COMMON_ON_BY_DEFAULT;
const NEXT_RUN: ::texts::Text = super::ABOUT_NEXT_RUN;
const AT_ONCE: ::texts::Text = super::ABOUT_AT_ONCE;
const NO_DEFAULT: ::texts::Text = super::ABOUT_NO_DEFAULT;
const EMPTY: ::texts::Text = super::ABOUT_EMPTY;
const VM_ONLY: ::texts::Text = super::ABOUT_VM_ONLY;
const SHOWN: ::texts::Text = super::ABOUT_SHOWN;
const ASK_TOOL: ::texts::Text = super::ABOUT_ASK_TOOL;
const TOOL_CHANGE: ::texts::Text = super::ABOUT_TOOL_CHANGE;
const AFTER_SAVE: ::texts::Text = super::ABOUT_AFTER_SAVE;
const QUIET: ::texts::Text = super::ABOUT_QUIET;
const PHONE_CHANGE: ::texts::Text = super::ABOUT_PHONE_CHANGE;
const PHONE_DEFAULT: ::texts::Text = super::ABOUT_PHONE_DEFAULT;

pub fn micro_vm_missing(reason: MicroVmRefusal) -> Option<(&'static str, &'static About)> {
    match reason {
        MicroVmRefusal::MissingSidecar => Some((
            super::ABOUT_CLOUD_HYPERVISOR_AND_VIRTIOFSD_MISSING.as_str(),
            &[
                super::ABOUT_MICRO_VM_REFUSAL_MISSING_SIDECAR_WHAT,
                super::ABOUT_MICRO_VM_REFUSAL_MISSING_SIDECAR_CHANGE,
                SHOWN,
            ],
        )),
        MicroVmRefusal::MissingKvm => Some((
            super::ABOUT_NO_ACCESS_TO_DEV_KVM.as_str(),
            &[
                super::ABOUT_MICRO_VM_REFUSAL_MISSING_KVM_WHAT,
                super::ABOUT_MICRO_VM_REFUSAL_MISSING_KVM_CHANGE,
                SHOWN,
            ],
        )),
        MicroVmRefusal::UserNamespaceDenied => Some((
            super::ABOUT_USER_NAMESPACES_NOT_ALLOWED.as_str(),
            &[
                super::ABOUT_MICRO_VM_REFUSAL_USER_NAMESPACE_DENIED_WHAT,
                super::ABOUT_MICRO_VM_REFUSAL_USER_NAMESPACE_DENIED_CHANGE,
                SHOWN,
            ],
        )),
        _ => None,
    }
}
pub const ABOUT_ROW_PHONE_RELAY: About =
    [super::ABOUT_ROW_PHONE_RELAY_WHAT, super::ABOUT_ROW_PHONE_RELAY_CHANGE, SHOWN];
pub const ABOUT_ROW_KEPT_RUN: About =
    [super::ABOUT_ROW_KEPT_RUN_WHAT, super::ABOUT_ROW_KEPT_RUN_CHANGE, NO_DEFAULT];
pub const ABOUT_REPOSITORY_ACCESS: About = [
    super::ABOUT_REPOSITORY_ACCESS_WHAT,
    super::ABOUT_REPOSITORY_ACCESS_CHANGE,
    super::COMMON_ACCESS_NEVER_EXPIRES_BY_ITSELF,
];

pub const fn setting_about(id: SettingId) -> &'static About {
    match id {
        SettingId::AutomaticFetchScope => &[
            super::ABOUT_SETTING_ID_AUTOMATIC_FETCH_SCOPE_WHAT,
            super::ABOUT_SETTING_ID_AUTOMATIC_FETCH_SCOPE_CHANGE,
            super::ABOUT_SETTING_ID_AUTOMATIC_FETCH_SCOPE_DEFAULT,
        ],
        SettingId::AutomaticFetchInterval => &[
            super::ABOUT_SETTING_ID_AUTOMATIC_FETCH_INTERVAL_WHAT,
            super::ABOUT_SETTING_ID_AUTOMATIC_FETCH_INTERVAL_CHANGE,
            super::ABOUT_SETTING_ID_AUTOMATIC_FETCH_INTERVAL_DEFAULT,
        ],
        SettingId::AutomaticFetchPrune => &[
            super::ABOUT_SETTING_ID_AUTOMATIC_FETCH_PRUNE_WHAT,
            super::ABOUT_SETTING_ID_AUTOMATIC_FETCH_PRUNE_CHANGE,
            OFF,
        ],
        SettingId::Language => &[
            super::ABOUT_SETTING_ID_LANGUAGE_WHAT,
            super::ABOUT_SETTING_ID_LANGUAGE_CHANGE,
            super::ABOUT_SETTING_ID_LANGUAGE_DEFAULT,
        ],
        SettingId::RestoreSessionOnLaunch => &[
            super::ABOUT_SETTING_ID_RESTORE_SESSION_ON_LAUNCH_WHAT,
            super::ABOUT_SETTING_ID_RESTORE_SESSION_ON_LAUNCH_CHANGE,
            OFF,
        ],
        SettingId::AskBeforeMultilinePaste => &[
            super::ABOUT_SETTING_ID_ASK_BEFORE_MULTILINE_PASTE_WHAT,
            super::ABOUT_SETTING_ID_ASK_BEFORE_MULTILINE_PASTE_CHANGE,
            ON,
        ],
        SettingId::FeedbackEmail => &[
            super::ABOUT_SETTING_ID_FEEDBACK_EMAIL_WHAT,
            super::ABOUT_SETTING_ID_FEEDBACK_EMAIL_CHANGE,
            EMPTY,
        ],
        SettingId::FeedbackIdentified => &[
            super::ABOUT_SETTING_ID_FEEDBACK_IDENTIFIED_WHAT,
            super::ABOUT_SETTING_ID_FEEDBACK_IDENTIFIED_CHANGE,
            OFF,
        ],
        SettingId::ShowPointer => &[
            super::ABOUT_SETTING_ID_SHOW_POINTER_WHAT,
            super::ABOUT_SETTING_ID_SHOW_POINTER_CHANGE,
            super::ABOUT_SETTING_ID_SHOW_POINTER_DEFAULT,
        ],
        SettingId::TeamRelay => &[
            super::ABOUT_SETTING_ID_TEAM_RELAY_WHAT,
            super::ABOUT_SETTING_ID_TEAM_RELAY_CHANGE,
            super::ABOUT_SETTING_ID_TEAM_RELAY_DEFAULT,
        ],
        SettingId::TeamRelayUrl => &[
            super::ABOUT_SETTING_ID_TEAM_RELAY_URL_WHAT,
            super::ABOUT_SETTING_ID_TEAM_RELAY_URL_CHANGE,
            super::ABOUT_SETTING_ID_TEAM_RELAY_URL_DEFAULT,
        ],
        SettingId::ShareWeeklyTotals => &[
            super::ABOUT_SETTING_ID_SHARE_WEEKLY_TOTALS_WHAT,
            super::ABOUT_SETTING_ID_SHARE_WEEKLY_TOTALS_CHANGE,
            OFF,
        ],
        SettingId::NotifyChecks => &[
            super::ABOUT_SETTING_ID_NOTIFY_CHECKS_WHAT,
            super::ABOUT_SETTING_ID_NOTIFY_CHECKS_CHANGE,
            OFF,
        ],
        SettingId::NotifyAgentWaiting => &[
            super::ABOUT_SETTING_ID_NOTIFY_AGENT_WAITING_WHAT,
            super::ABOUT_SETTING_ID_NOTIFY_AGENT_WAITING_CHANGE,
            OFF,
        ],
        SettingId::NotifyAgentFinished => {
            &[super::ABOUT_SETTING_ID_NOTIFY_AGENT_FINISHED_WHAT, QUIET, OFF]
        }
        SettingId::NotifyAgentFailed => {
            &[super::ABOUT_SETTING_ID_NOTIFY_AGENT_FAILED_WHAT, QUIET, OFF]
        }
        SettingId::NotifyNightBuild => {
            &[super::ABOUT_SETTING_ID_NOTIFY_NIGHT_BUILD_WHAT, QUIET, OFF]
        }
        SettingId::NotifyReviewRequested => {
            &[super::ABOUT_SETTING_ID_NOTIFY_REVIEW_REQUESTED_WHAT, QUIET, OFF]
        }
        SettingId::NotifyReviewReceived => {
            &[super::ABOUT_SETTING_ID_NOTIFY_REVIEW_RECEIVED_WHAT, QUIET, OFF]
        }
        SettingId::NotifyTitles => &[
            super::ABOUT_SETTING_ID_NOTIFY_TITLES_WHAT,
            super::ABOUT_SETTING_ID_NOTIFY_TITLES_CHANGE,
            OFF,
        ],
        SettingId::NotifyQuietHours => &[
            super::ABOUT_SETTING_ID_NOTIFY_QUIET_HOURS_WHAT,
            super::ABOUT_SETTING_ID_NOTIFY_QUIET_HOURS_CHANGE,
            OFF,
        ],
        SettingId::NotifyQuietFrom => &[
            super::ABOUT_SETTING_ID_NOTIFY_QUIET_FROM_WHAT,
            super::COMMON_IT_ONLY_COUNTS_WHILE_QUIET_HOURS,
            super::ABOUT_SETTING_ID_NOTIFY_QUIET_FROM_DEFAULT,
        ],
        SettingId::NotifyQuietUntil => &[
            super::ABOUT_SETTING_ID_NOTIFY_QUIET_UNTIL_WHAT,
            super::COMMON_IT_ONLY_COUNTS_WHILE_QUIET_HOURS,
            super::ABOUT_SETTING_ID_NOTIFY_QUIET_UNTIL_DEFAULT,
        ],
        SettingId::NotifyNightSummaryAt => &[
            super::ABOUT_SETTING_ID_NOTIFY_NIGHT_SUMMARY_AT_WHAT,
            super::ABOUT_SETTING_ID_NOTIFY_NIGHT_SUMMARY_AT_CHANGE,
            super::ABOUT_SETTING_ID_NOTIFY_NIGHT_SUMMARY_AT_DEFAULT,
        ],
        SettingId::Density => &[
            super::ABOUT_SETTING_ID_DENSITY_WHAT,
            super::ABOUT_SETTING_ID_DENSITY_CHANGE,
            super::ABOUT_SETTING_ID_DENSITY_DEFAULT,
        ],
        SettingId::Theme => &[
            super::ABOUT_SETTING_ID_THEME_WHAT,
            super::ABOUT_SETTING_ID_THEME_CHANGE,
            super::ABOUT_SETTING_ID_THEME_DEFAULT,
        ],
        SettingId::Accent => {
            &[super::ABOUT_SETTING_ID_ACCENT_WHAT, AT_ONCE, super::ABOUT_SETTING_ID_ACCENT_DEFAULT]
        }
        SettingId::SyntaxScheme => &[
            super::ABOUT_SETTING_ID_SYNTAX_SCHEME_WHAT,
            AT_ONCE,
            super::ABOUT_SETTING_ID_SYNTAX_SCHEME_DEFAULT,
        ],
        SettingId::SyntaxColors => &[
            super::ABOUT_SETTING_ID_SYNTAX_COLORS_WHAT,
            super::ABOUT_SETTING_ID_SYNTAX_COLORS_CHANGE,
            NO_DEFAULT,
        ],
        SettingId::FontSizePx => &[
            super::ABOUT_SETTING_ID_FONT_SIZE_PX_WHAT,
            AT_ONCE,
            super::ABOUT_SETTING_ID_FONT_SIZE_PX_DEFAULT,
        ],
        SettingId::ScalePercent => &[
            super::ABOUT_SETTING_ID_SCALE_PERCENT_WHAT,
            AT_ONCE,
            super::ABOUT_SETTING_ID_SCALE_PERCENT_DEFAULT,
        ],
        SettingId::GraphHoverLineage => &[
            super::ABOUT_SETTING_ID_GRAPH_HOVER_LINEAGE_WHAT,
            super::ABOUT_SETTING_ID_GRAPH_HOVER_LINEAGE_CHANGE,
            super::ABOUT_SETTING_ID_GRAPH_HOVER_LINEAGE_DEFAULT,
        ],
        SettingId::MarkAgentCommits => &[
            super::ABOUT_SETTING_ID_MARK_AGENT_COMMITS_WHAT,
            super::ABOUT_SETTING_ID_MARK_AGENT_COMMITS_CHANGE,
            OFF,
        ],
        SettingId::DiffLayout => &[
            super::ABOUT_SETTING_ID_DIFF_LAYOUT_WHAT,
            AT_ONCE,
            super::ABOUT_SETTING_ID_DIFF_LAYOUT_DEFAULT,
        ],
        SettingId::DiffScope => &[
            super::ABOUT_SETTING_ID_DIFF_SCOPE_WHAT,
            super::ABOUT_SETTING_ID_DIFF_SCOPE_CHANGE,
            super::ABOUT_SETTING_ID_DIFF_SCOPE_DEFAULT,
        ],
        SettingId::AfterReviewSubmit => &[
            super::ABOUT_SETTING_ID_AFTER_REVIEW_SUBMIT_WHAT,
            super::ABOUT_SETTING_ID_AFTER_REVIEW_SUBMIT_CHANGE,
            super::ABOUT_SETTING_ID_AFTER_REVIEW_SUBMIT_DEFAULT,
        ],
        SettingId::ReviewOrder => &[
            super::ABOUT_SETTING_ID_REVIEW_ORDER_WHAT,
            super::ABOUT_SETTING_ID_REVIEW_ORDER_CHANGE,
            NO_DEFAULT,
        ],
        SettingId::DependencyNetworkMode => &[
            super::ABOUT_SETTING_ID_DEPENDENCY_NETWORK_MODE_WHAT,
            super::ABOUT_SETTING_ID_DEPENDENCY_NETWORK_MODE_CHANGE,
            super::ABOUT_SETTING_ID_DEPENDENCY_NETWORK_MODE_DEFAULT,
        ],
        SettingId::EnabledEcosystems => &[
            super::ABOUT_SETTING_ID_ENABLED_ECOSYSTEMS_WHAT,
            super::ABOUT_SETTING_ID_ENABLED_ECOSYSTEMS_CHANGE,
            super::ABOUT_SETTING_ID_ENABLED_ECOSYSTEMS_DEFAULT,
        ],
        SettingId::SyncCadenceHours => &[
            super::ABOUT_SETTING_ID_SYNC_CADENCE_HOURS_WHAT,
            super::ABOUT_SETTING_ID_SYNC_CADENCE_HOURS_CHANGE,
            super::ABOUT_SETTING_ID_SYNC_CADENCE_HOURS_DEFAULT,
        ],
        SettingId::CorpusBudgetBytes => &[
            super::ABOUT_SETTING_ID_CORPUS_BUDGET_BYTES_WHAT,
            super::ABOUT_SETTING_ID_CORPUS_BUDGET_BYTES_CHANGE,
            super::COMMON_THE_DEFAULT_IS_1_GIB,
        ],
        SettingId::DefaultIntegration => &[
            super::ABOUT_SETTING_ID_DEFAULT_INTEGRATION_WHAT,
            super::ABOUT_SETTING_ID_DEFAULT_INTEGRATION_CHANGE,
            super::ABOUT_SETTING_ID_DEFAULT_INTEGRATION_DEFAULT,
        ],
        SettingId::ShowIntegrationChoiceMenu => &[
            super::ABOUT_SETTING_ID_SHOW_INTEGRATION_CHOICE_MENU_WHAT,
            super::ABOUT_SETTING_ID_SHOW_INTEGRATION_CHOICE_MENU_CHANGE,
            ON,
        ],
        SettingId::OfflineQuotaBytes => &[
            super::ABOUT_SETTING_ID_OFFLINE_QUOTA_BYTES_WHAT,
            super::ABOUT_SETTING_ID_OFFLINE_QUOTA_BYTES_CHANGE,
            super::ABOUT_SETTING_ID_OFFLINE_QUOTA_BYTES_DEFAULT,
        ],
        SettingId::ShowEngineMetrics => &[
            super::ABOUT_SETTING_ID_SHOW_ENGINE_METRICS_WHAT,
            super::ABOUT_SETTING_ID_SHOW_ENGINE_METRICS_CHANGE,
            OFF,
        ],
        SettingId::KeyboardBindings => &[
            super::ABOUT_SETTING_ID_KEYBOARD_BINDINGS_WHAT,
            super::ABOUT_SETTING_ID_KEYBOARD_BINDINGS_CHANGE,
            super::ABOUT_SETTING_ID_KEYBOARD_BINDINGS_DEFAULT,
        ],
        SettingId::ReviewerCli => &[
            super::ABOUT_SETTING_ID_REVIEWER_CLI_WHAT,
            NEXT_RUN,
            super::COMMON_THE_DEFAULT_IS_CODEX,
        ],
        SettingId::FeatureCli => &[
            super::ABOUT_SETTING_ID_FEATURE_CLI_WHAT,
            NEXT_RUN,
            super::COMMON_THE_DEFAULT_IS_CODEX,
        ],
        SettingId::ConflictCli => &[
            super::ABOUT_SETTING_ID_CONFLICT_CLI_WHAT,
            NEXT_RUN,
            super::COMMON_THE_DEFAULT_IS_CODEX,
        ],
        SettingId::CodexModel => &[
            super::ABOUT_SETTING_ID_CODEX_MODEL_WHAT,
            NEXT_RUN,
            super::COMMON_EMPTY_BY_DEFAULT_WHICH_USES_THE,
        ],
        SettingId::ClaudeCodeModel => &[
            super::ABOUT_SETTING_ID_CLAUDE_CODE_MODEL_WHAT,
            NEXT_RUN,
            super::COMMON_EMPTY_BY_DEFAULT_WHICH_USES_THE,
        ],
        SettingId::AntigravityModel => &[
            super::ABOUT_SETTING_ID_ANTIGRAVITY_MODEL_WHAT,
            NEXT_RUN,
            super::COMMON_EMPTY_BY_DEFAULT_WHICH_USES_THE,
        ],
        SettingId::MaxConcurrentAgents => &[
            super::ABOUT_SETTING_ID_MAX_CONCURRENT_AGENTS_WHAT,
            super::ABOUT_SETTING_ID_MAX_CONCURRENT_AGENTS_CHANGE,
            super::ABOUT_SETTING_ID_MAX_CONCURRENT_AGENTS_DEFAULT,
        ],
        SettingId::ContinueWithOtherAccountAtLimit => &[
            super::ABOUT_SETTING_ID_CONTINUE_WITH_OTHER_ACCOUNT_AT_LIMIT_WHAT,
            super::ABOUT_SETTING_ID_CONTINUE_WITH_OTHER_ACCOUNT_AT_LIMIT_CHANGE,
            super::ABOUT_SETTING_ID_CONTINUE_WITH_OTHER_ACCOUNT_AT_LIMIT_DEFAULT,
        ],
        SettingId::NetworkPolicy => &[
            super::ABOUT_SETTING_ID_NETWORK_POLICY_WHAT,
            super::ABOUT_SETTING_ID_NETWORK_POLICY_CHANGE,
            super::ABOUT_SETTING_ID_NETWORK_POLICY_DEFAULT,
        ],
        SettingId::MicrovmScratchRoot => &[
            super::ABOUT_SETTING_ID_MICROVM_SCRATCH_ROOT_WHAT,
            super::ABOUT_SETTING_ID_MICROVM_SCRATCH_ROOT_CHANGE,
            super::ABOUT_SETTING_ID_MICROVM_SCRATCH_ROOT_DEFAULT,
        ],
        SettingId::CpuCount => &[
            super::ABOUT_SETTING_ID_CPU_COUNT_WHAT,
            VM_ONLY,
            super::ABOUT_SETTING_ID_CPU_COUNT_DEFAULT,
        ],
        SettingId::MemoryBytes => &[
            super::ABOUT_SETTING_ID_MEMORY_BYTES_WHAT,
            VM_ONLY,
            super::COMMON_THE_DEFAULT_IS_1_GIB,
        ],
        SettingId::RuntimeSeconds => &[
            super::ABOUT_SETTING_ID_RUNTIME_SECONDS_WHAT,
            super::ABOUT_SETTING_ID_RUNTIME_SECONDS_CHANGE,
            super::ABOUT_SETTING_ID_RUNTIME_SECONDS_DEFAULT,
        ],
        SettingId::OutputBytes => &[
            super::ABOUT_SETTING_ID_OUTPUT_BYTES_WHAT,
            VM_ONLY,
            super::ABOUT_SETTING_ID_OUTPUT_BYTES_DEFAULT,
        ],
        SettingId::WorktreeParentTemplate => &[
            super::ABOUT_SETTING_ID_WORKTREE_PARENT_TEMPLATE_WHAT,
            super::ABOUT_SETTING_ID_WORKTREE_PARENT_TEMPLATE_CHANGE,
            super::ABOUT_SETTING_ID_WORKTREE_PARENT_TEMPLATE_DEFAULT,
        ],
        SettingId::WorktreeBranchPrefix => &[
            super::ABOUT_SETTING_ID_WORKTREE_BRANCH_PREFIX_WHAT,
            super::ABOUT_SETTING_ID_WORKTREE_BRANCH_PREFIX_CHANGE,
            super::ABOUT_SETTING_ID_WORKTREE_BRANCH_PREFIX_DEFAULT,
        ],
        SettingId::StructuralMerge => &[
            super::ABOUT_SETTING_ID_STRUCTURAL_MERGE_WHAT,
            super::ABOUT_SETTING_ID_STRUCTURAL_MERGE_CHANGE,
            ON,
        ],
        SettingId::PullRequestsAutomaticSync => &[
            super::ABOUT_SETTING_ID_PULL_REQUESTS_AUTOMATIC_SYNC_WHAT,
            super::ABOUT_SETTING_ID_PULL_REQUESTS_AUTOMATIC_SYNC_CHANGE,
            ON,
        ],
    }
}
pub const fn signing_about(key: SigningKey) -> &'static About {
    match key {
        SigningKey::UserName => &[
            super::ABOUT_SIGNING_KEY_USER_NAME_WHAT,
            super::ABOUT_SIGNING_KEY_USER_NAME_CHANGE,
            NO_DEFAULT,
        ],
        SigningKey::UserEmail => &[
            super::ABOUT_SIGNING_KEY_USER_EMAIL_WHAT,
            super::ABOUT_SIGNING_KEY_USER_EMAIL_CHANGE,
            NO_DEFAULT,
        ],
        SigningKey::Format => &[
            super::ABOUT_SIGNING_KEY_FORMAT_WHAT,
            super::ABOUT_SIGNING_KEY_FORMAT_CHANGE,
            super::ABOUT_SIGNING_KEY_FORMAT_DEFAULT,
        ],
        SigningKey::Key => {
            &[super::ABOUT_SIGNING_KEY_KEY_WHAT, super::ABOUT_SIGNING_KEY_KEY_CHANGE, NO_DEFAULT]
        }
        SigningKey::CommitSign => &[
            super::ABOUT_SIGNING_KEY_COMMIT_SIGN_WHAT,
            super::ABOUT_SIGNING_KEY_COMMIT_SIGN_CHANGE,
            OFF,
        ],
        SigningKey::TagSign => {
            &[super::ABOUT_SIGNING_KEY_TAG_SIGN_WHAT, super::ABOUT_SIGNING_KEY_TAG_SIGN_CHANGE, OFF]
        }
        SigningKey::GpgProgram => &[
            super::ABOUT_SIGNING_KEY_GPG_PROGRAM_WHAT,
            super::COMMON_SET_IT_WHEN_YOURS_IS_NOT,
            super::ABOUT_SIGNING_KEY_GPG_PROGRAM_DEFAULT,
        ],
        SigningKey::SshProgram => &[
            super::ABOUT_SIGNING_KEY_SSH_PROGRAM_WHAT,
            super::COMMON_SET_IT_WHEN_YOURS_IS_NOT,
            super::ABOUT_SIGNING_KEY_SSH_PROGRAM_DEFAULT,
        ],
    }
}
pub const fn tool_about(group: ToolGroup) -> &'static About {
    match group {
        ToolGroup::Read => &[super::ABOUT_TOOL_GROUP_READ_WHAT, ASK_TOOL, TOOL_CHANGE],
        ToolGroup::Worktree => &[super::ABOUT_TOOL_GROUP_WORKTREE_WHAT, ASK_TOOL, TOOL_CHANGE],
        ToolGroup::Reviews => &[super::ABOUT_TOOL_GROUP_REVIEWS_WHAT, ASK_TOOL, TOOL_CHANGE],
        ToolGroup::Tickets => &[super::ABOUT_TOOL_GROUP_TICKETS_WHAT, ASK_TOOL, TOOL_CHANGE],
        ToolGroup::Delivery => &[super::ABOUT_TOOL_GROUP_DELIVERY_WHAT, ASK_TOOL, TOOL_CHANGE],
    }
}
pub const fn capability_about(capability: CompanionCapability) -> &'static About {
    match capability {
        CompanionCapability::SubmitReviews => {
            &[super::ABOUT_COMPANION_CAPABILITY_SUBMIT_REVIEWS_WHAT, PHONE_CHANGE, PHONE_DEFAULT]
        }
        CompanionCapability::WriteReviews => {
            &[super::ABOUT_COMPANION_CAPABILITY_WRITE_REVIEWS_WHAT, PHONE_CHANGE, PHONE_DEFAULT]
        }
        CompanionCapability::ManagePullRequests => &[
            super::ABOUT_COMPANION_CAPABILITY_MANAGE_PULL_REQUESTS_WHAT,
            PHONE_CHANGE,
            PHONE_DEFAULT,
        ],
        CompanionCapability::MergePullRequests => &[
            super::ABOUT_COMPANION_CAPABILITY_MERGE_PULL_REQUESTS_WHAT,
            PHONE_CHANGE,
            PHONE_DEFAULT,
        ],
        CompanionCapability::ChangeRepository => {
            &[super::ABOUT_COMPANION_CAPABILITY_CHANGE_REPOSITORY_WHAT, PHONE_CHANGE, PHONE_DEFAULT]
        }
        CompanionCapability::SyncRepository => {
            &[super::ABOUT_COMPANION_CAPABILITY_SYNC_REPOSITORY_WHAT, PHONE_CHANGE, PHONE_DEFAULT]
        }
        CompanionCapability::RewriteRepository => &[
            super::ABOUT_COMPANION_CAPABILITY_REWRITE_REPOSITORY_WHAT,
            PHONE_CHANGE,
            PHONE_DEFAULT,
        ],
        CompanionCapability::OverwriteRemote => {
            &[super::ABOUT_COMPANION_CAPABILITY_OVERWRITE_REMOTE_WHAT, PHONE_CHANGE, PHONE_DEFAULT]
        }
        CompanionCapability::StartAgents => {
            &[super::ABOUT_COMPANION_CAPABILITY_START_AGENTS_WHAT, PHONE_CHANGE, PHONE_DEFAULT]
        }
        CompanionCapability::WriteIssues => {
            &[super::ABOUT_COMPANION_CAPABILITY_WRITE_ISSUES_WHAT, PHONE_CHANGE, PHONE_DEFAULT]
        }
        CompanionCapability::DecideApprovals => {
            &[super::ABOUT_COMPANION_CAPABILITY_DECIDE_APPROVALS_WHAT, PHONE_CHANGE, PHONE_DEFAULT]
        }
        CompanionCapability::DecideToolCalls => {
            &[super::ABOUT_COMPANION_CAPABILITY_DECIDE_TOOL_CALLS_WHAT, PHONE_CHANGE, PHONE_DEFAULT]
        }
        CompanionCapability::ReadToolOutput => {
            &[super::ABOUT_COMPANION_CAPABILITY_READ_TOOL_OUTPUT_WHAT, PHONE_CHANGE, PHONE_DEFAULT]
        }
        CompanionCapability::SteerRuns => {
            &[super::ABOUT_COMPANION_CAPABILITY_STEER_RUNS_WHAT, PHONE_CHANGE, PHONE_DEFAULT]
        }
        CompanionCapability::CancelRuns => {
            &[super::ABOUT_COMPANION_CAPABILITY_CANCEL_RUNS_WHAT, PHONE_CHANGE, PHONE_DEFAULT]
        }
    }
}
pub const fn account_field_about(field: AccountField, kind: IntegrationKind) -> &'static About {
    match field {
        AccountField::Token if matches!(kind, IntegrationKind::GitLab) => &[
            super::ABOUT_INTEGRATION_KIND_GIT_LAB_WHAT,
            super::COMMON_IT_IS_KEPT_IN_THE_SYSTEM,
            super::COMMON_WHEN_EDITING_EMPTY_KEEPS_THE_STORED,
        ],
        AccountField::Token if matches!(kind, IntegrationKind::GitHub) => &[
            super::ABOUT_INTEGRATION_KIND_GIT_HUB_WHAT,
            super::COMMON_IT_IS_KEPT_IN_THE_SYSTEM,
            super::COMMON_WHEN_EDITING_EMPTY_KEEPS_THE_STORED,
        ],
        AccountField::Token if matches!(kind, IntegrationKind::Forgejo) => &[
            super::ABOUT_INTEGRATION_KIND_FORGEJO_WHAT,
            super::ABOUT_INTEGRATION_KIND_FORGEJO_CHANGE,
            super::COMMON_WHEN_EDITING_EMPTY_KEEPS_THE_STORED,
        ],
        AccountField::ApiOrigin => &[
            super::ABOUT_ACCOUNT_FIELD_API_ORIGIN_WHAT,
            super::ABOUT_ACCOUNT_FIELD_API_ORIGIN_CHANGE,
            NO_DEFAULT,
        ],
        AccountField::WebOrigin => &[
            super::ABOUT_ACCOUNT_FIELD_WEB_ORIGIN_WHAT,
            super::ABOUT_ACCOUNT_FIELD_WEB_ORIGIN_CHANGE,
            NO_DEFAULT,
        ],
        AccountField::Token => &[
            super::ABOUT_ACCOUNT_FIELD_TOKEN_WHAT,
            super::COMMON_IT_IS_KEPT_IN_THE_SYSTEM,
            super::COMMON_WHEN_EDITING_EMPTY_KEEPS_THE_STORED,
        ],
        AccountField::Proxy => {
            &[super::ABOUT_ACCOUNT_FIELD_PROXY_WHAT, super::ABOUT_ACCOUNT_FIELD_PROXY_CHANGE, EMPTY]
        }
        AccountField::TrustedRoot => &[
            super::ABOUT_ACCOUNT_FIELD_TRUSTED_ROOT_WHAT,
            super::ABOUT_ACCOUNT_FIELD_TRUSTED_ROOT_CHANGE,
            EMPTY,
        ],
        AccountField::BaseUrl => &[
            super::ABOUT_ACCOUNT_FIELD_BASE_URL_WHAT,
            super::ABOUT_ACCOUNT_FIELD_BASE_URL_CHANGE,
            NO_DEFAULT,
        ],
        AccountField::Email => &[
            super::ABOUT_ACCOUNT_FIELD_EMAIL_WHAT,
            super::ABOUT_ACCOUNT_FIELD_EMAIL_CHANGE,
            NO_DEFAULT,
        ],
        AccountField::Label => &[
            super::ABOUT_ACCOUNT_FIELD_LABEL_WHAT,
            super::COMMON_IT_CHANGES_ONLY_WHAT_YOU_SEE,
            NO_DEFAULT,
        ],
    }
}
pub const fn ai_help_field_about(field: AiHelpFormField) -> &'static About {
    match field {
        AiHelpFormField::Address => &[
            super::ABOUT_AI_HELP_FORM_FIELD_ADDRESS_WHAT,
            super::ABOUT_AI_HELP_FORM_FIELD_ADDRESS_CHANGE,
            NO_DEFAULT,
        ],
        AiHelpFormField::SharedModel => {
            &[super::ABOUT_AI_HELP_FORM_FIELD_SHARED_MODEL_WHAT, AFTER_SAVE, NO_DEFAULT]
        }
        AiHelpFormField::MessageModel => {
            &[super::ABOUT_AI_HELP_FORM_FIELD_MESSAGE_MODEL_WHAT, AFTER_SAVE, NO_DEFAULT]
        }
        AiHelpFormField::ExplainModel => {
            &[super::ABOUT_AI_HELP_FORM_FIELD_EXPLAIN_MODEL_WHAT, AFTER_SAVE, NO_DEFAULT]
        }
        AiHelpFormField::SplitModel => {
            &[super::ABOUT_AI_HELP_FORM_FIELD_SPLIT_MODEL_WHAT, AFTER_SAVE, NO_DEFAULT]
        }
    }
}
pub const fn model_field_about(field: ModelField) -> &'static About {
    match field {
        ModelField::Label => &[
            super::ABOUT_MODEL_FIELD_LABEL_WHAT,
            super::COMMON_IT_CHANGES_ONLY_WHAT_YOU_SEE,
            NO_DEFAULT,
        ],
        ModelField::Url => {
            &[super::ABOUT_MODEL_FIELD_URL_WHAT, super::ABOUT_MODEL_FIELD_URL_CHANGE, NO_DEFAULT]
        }
        ModelField::Model => &[super::ABOUT_MODEL_FIELD_MODEL_WHAT, NEXT_RUN, NO_DEFAULT],
        ModelField::Key => {
            &[super::ABOUT_MODEL_FIELD_KEY_WHAT, super::ABOUT_MODEL_FIELD_KEY_CHANGE, NO_DEFAULT]
        }
        ModelField::LimitUsd => &[
            super::ABOUT_MODEL_FIELD_LIMIT_USD_WHAT,
            super::ABOUT_MODEL_FIELD_LIMIT_USD_CHANGE,
            super::COMMON_THE_STORED_LIMIT_IS_SHOWN_HERE,
        ],
        ModelField::LimitTokens => &[
            super::ABOUT_MODEL_FIELD_LIMIT_TOKENS_WHAT,
            super::ABOUT_MODEL_FIELD_LIMIT_TOKENS_CHANGE,
            super::COMMON_THE_STORED_LIMIT_IS_SHOWN_HERE,
        ],
    }
}
pub const fn layer_field_about(field: LayerField) -> &'static About {
    match field {
        LayerField::Name => {
            &[super::ABOUT_LAYER_FIELD_NAME_WHAT, super::ABOUT_LAYER_FIELD_NAME_CHANGE, NO_DEFAULT]
        }
        LayerField::Packages => &[
            super::ABOUT_LAYER_FIELD_PACKAGES_WHAT,
            super::ABOUT_LAYER_FIELD_PACKAGES_CHANGE,
            EMPTY,
        ],
        LayerField::Flake => {
            &[super::ABOUT_LAYER_FIELD_FLAKE_WHAT, super::ABOUT_LAYER_FIELD_FLAKE_CHANGE, EMPTY]
        }
    }
}
pub const fn menu_about(command: &ManagedCommand) -> &'static About {
    match command {
        ManagedCommand::SetModelEnabled { .. } => &ABOUT_MENU_ENABLE,
        ManagedCommand::SignInModel { .. }
        | ManagedCommand::BeginAntigravityTerms { account: Some(_), sign_in: true } => {
            &ABOUT_MENU_SIGN_IN
        }
        ManagedCommand::BeginAntigravityTerms { sign_in: false, .. } => &ABOUT_MENU_TERMS,
        ManagedCommand::DownloadAntigravity => &ABOUT_MENU_DOWNLOAD_ANTIGRAVITY,
        ManagedCommand::SignOutModel(_) => &ABOUT_MENU_SIGN_OUT,
        ManagedCommand::OpenLink(_) => &ABOUT_MENU_OPEN_LINK,
        ManagedCommand::CopyText(..) => &ABOUT_MENU_COPY,
        ManagedCommand::TestModelKey(_) => &ABOUT_MENU_TEST_KEY,
        ManagedCommand::BeginReplaceModelKey(_) => &ABOUT_MENU_REPLACE_KEY,
        ManagedCommand::SetModelAutomatic { .. } => &ABOUT_MENU_AUTOMATIC,
        ManagedCommand::BeginModelLimit { .. } => &ABOUT_MENU_LIMIT,
        ManagedCommand::BeginRenameModel { .. } => &ABOUT_MENU_RENAME,
        ManagedCommand::SetModelConcurrency { .. } => &ABOUT_MENU_CONCURRENCY,
        ManagedCommand::ReorderModels { .. } => &ABOUT_MENU_ORDER,
        ManagedCommand::BeginRemoveModel { .. } => &ABOUT_MENU_REMOVE,
        ManagedCommand::Disconnect(_)
        | ManagedCommand::RemoveTracker(_)
        | ManagedCommand::RemoveLeftoverCredentials(_)
        | ManagedCommand::BeginRemoveTracker(_)
        | ManagedCommand::BeginEditTracker(_)
        | ManagedCommand::RemoveModel { .. }
        | ManagedCommand::RenameModel { .. }
        | ManagedCommand::AddModel { .. }
        | ManagedCommand::ReplaceModelKey { .. }
        | ManagedCommand::SetModelLimit { .. }
        | ManagedCommand::ConnectModel(_)
        | ManagedCommand::BeginAntigravityTerms { account: None, sign_in: true }
        | ManagedCommand::ConfirmAntigravityTerms { .. }
        | ManagedCommand::AcceptAntigravityTerms
        | ManagedCommand::CancelModelLogin(_)
        | ManagedCommand::BeginAddModelKey
        | ManagedCommand::SubmitModelCode { .. }
        | ManagedCommand::SetModelMenu(_)
        | ManagedCommand::ActivateLayer(_)
        | ManagedCommand::RemoveLayer(_)
        | ManagedCommand::BuildLayer { .. }
        | ManagedCommand::RefreshLayers
        | ManagedCommand::FetchGuestLayer(_)
        | ManagedCommand::RemoveGuestLayer(_)
        | ManagedCommand::RemoveAllGuestLayers
        | ManagedCommand::PruneGuestLayers
        | ManagedCommand::RefreshGuestLayers
        | ManagedCommand::RefreshStorage
        | ManagedCommand::BeginRevokeConsent { .. }
        | ManagedCommand::RevokeConsent(_)
        | ManagedCommand::PairCompanion
        | ManagedCommand::SettleCompanion { .. }
        | ManagedCommand::AllowCompanion { .. }
        | ManagedCommand::BeginRevokeCompanion { .. }
        | ManagedCommand::RevokeCompanion(_)
        | ManagedCommand::ManageCompanion(_)
        | ManagedCommand::ShowCompanionPairing(_)
        | ManagedCommand::ShowCompanionDetails(_)
        | ManagedCommand::Fetch(_)
        | ManagedCommand::Push(_)
        | ManagedCommand::SetAiHelpSettings(_)
        | ManagedCommand::RevokeAiHelpConsent { .. } => &ABOUT_ROW_MODEL_ACCOUNT,
    }
}

pub const fn page_about(page: ManagedPage) -> &'static About {
    match page {
        ManagedPage::GitAccounts => &[
            super::ABOUT_MANAGED_PAGE_GIT_ACCOUNTS_WHAT,
            super::ABOUT_MANAGED_PAGE_GIT_ACCOUNTS_CHANGE,
            super::ABOUT_MANAGED_PAGE_GIT_ACCOUNTS_DEFAULT,
        ],
        ManagedPage::TeamSpace => &[
            super::ABOUT_MANAGED_PAGE_TEAM_SPACE_WHAT,
            super::ABOUT_MANAGED_PAGE_TEAM_SPACE_CHANGE,
            super::ABOUT_MANAGED_PAGE_TEAM_SPACE_DEFAULT,
        ],
        ManagedPage::ModelProviders => &[
            super::ABOUT_MANAGED_PAGE_MODEL_PROVIDERS_WHAT,
            super::ABOUT_MANAGED_PAGE_MODEL_PROVIDERS_CHANGE,
            super::ABOUT_MANAGED_PAGE_MODEL_PROVIDERS_DEFAULT,
        ],
        ManagedPage::AiHelp => &[
            super::ABOUT_MANAGED_PAGE_AI_HELP_WHAT,
            super::ABOUT_MANAGED_PAGE_AI_HELP_CHANGE,
            super::ABOUT_MANAGED_PAGE_AI_HELP_DEFAULT,
        ],
        ManagedPage::GuestImage => &[
            super::ABOUT_MANAGED_PAGE_GUEST_IMAGE_WHAT,
            super::ABOUT_MANAGED_PAGE_GUEST_IMAGE_CHANGE,
            super::ABOUT_MANAGED_PAGE_GUEST_IMAGE_DEFAULT,
        ],
        ManagedPage::UserLayers => &[
            super::ABOUT_MANAGED_PAGE_USER_LAYERS_WHAT,
            super::ABOUT_MANAGED_PAGE_USER_LAYERS_CHANGE,
            super::ABOUT_MANAGED_PAGE_USER_LAYERS_DEFAULT,
        ],
        ManagedPage::EngineRemotes => &[
            super::ABOUT_MANAGED_PAGE_ENGINE_REMOTES_WHAT,
            super::ABOUT_MANAGED_PAGE_ENGINE_REMOTES_CHANGE,
            super::ABOUT_MANAGED_PAGE_ENGINE_REMOTES_DEFAULT,
        ],
        ManagedPage::RepositoryAccess => &[
            super::ABOUT_MANAGED_PAGE_REPOSITORY_ACCESS_WHAT,
            super::ABOUT_MANAGED_PAGE_REPOSITORY_ACCESS_CHANGE,
            super::COMMON_ACCESS_NEVER_EXPIRES_BY_ITSELF,
        ],
        ManagedPage::Companion => &[
            super::ABOUT_MANAGED_PAGE_COMPANION_WHAT,
            super::ABOUT_MANAGED_PAGE_COMPANION_CHANGE,
            super::ABOUT_MANAGED_PAGE_COMPANION_DEFAULT,
        ],
        ManagedPage::About => {
            &[super::ABOUT_MANAGED_PAGE_ABOUT_WHAT, super::ABOUT_MANAGED_PAGE_ABOUT_CHANGE, SHOWN]
        }
    }
}
pub const RULE_SWITCH_ABOUT: About = [
    super::ABOUT_RULE_SWITCH_ABOUT_WHAT,
    super::ABOUT_RULE_SWITCH_ABOUT_CHANGE,
    super::ABOUT_RULE_SWITCH_ABOUT_DEFAULT,
];
pub const SKILL_SWITCH_ABOUT: About = [
    super::ABOUT_SKILL_SWITCH_ABOUT_WHAT,
    super::ABOUT_SKILL_SWITCH_ABOUT_CHANGE,
    super::COMMON_OFF_BY_DEFAULT,
];
pub const SERVER_SWITCH_ABOUT: About = [
    super::ABOUT_SERVER_SWITCH_ABOUT_WHAT,
    super::ABOUT_SERVER_SWITCH_ABOUT_CHANGE,
    super::COMMON_OFF_BY_DEFAULT,
];

pub const fn credential_about(reason: CredentialStoreUnavailableReason) -> &'static About {
    match reason {
        CredentialStoreUnavailableReason::Slow => &[
            super::ACCOUNT_CREDENTIAL_WAITING,
            super::COMMON_DISCONNECT_REMOVES_THE_ACCOUNT_SO_YOU,
            NO_DEFAULT,
        ],
        CredentialStoreUnavailableReason::PromptPending => &[
            super::ACCOUNT_CREDENTIAL_PROMPT_CLOSED,
            super::COMMON_DISCONNECT_REMOVES_THE_ACCOUNT_SO_YOU,
            NO_DEFAULT,
        ],
        CredentialStoreUnavailableReason::Locked => &[
            super::ACCOUNT_CREDENTIAL_LOCKED,
            super::COMMON_DISCONNECT_REMOVES_THE_ACCOUNT_SO_YOU,
            NO_DEFAULT,
        ],
        CredentialStoreUnavailableReason::Denied => &[
            super::ACCOUNT_CREDENTIAL_DENIED,
            super::COMMON_DISCONNECT_REMOVES_THE_ACCOUNT_SO_YOU,
            NO_DEFAULT,
        ],
        CredentialStoreUnavailableReason::ServiceMissing => &[
            super::ACCOUNT_CREDENTIAL_SERVICE_MISSING,
            super::COMMON_DISCONNECT_REMOVES_THE_ACCOUNT_SO_YOU,
            NO_DEFAULT,
        ],
        CredentialStoreUnavailableReason::Unopenable => &[
            super::ACCOUNT_CREDENTIAL_UNOPENABLE,
            super::COMMON_DISCONNECT_REMOVES_THE_ACCOUNT_SO_YOU,
            NO_DEFAULT,
        ],
        CredentialStoreUnavailableReason::Unrecognised => &[
            super::ACCOUNT_CREDENTIAL_UNRECOGNISED,
            super::COMMON_DISCONNECT_REMOVES_THE_ACCOUNT_SO_YOU,
            NO_DEFAULT,
        ],
        CredentialStoreUnavailableReason::Unfinished => &[
            super::ACCOUNT_CREDENTIAL_UNFINISHED,
            super::COMMON_DISCONNECT_REMOVES_THE_ACCOUNT_SO_YOU,
            NO_DEFAULT,
        ],
    }
}

pub const fn delivery_about(reason: NotificationRejection) -> &'static About {
    match reason {
        NotificationRejection::NoService => &[
            super::NOTIFICATION_NO_SERVICE,
            super::COMMON_THE_NEXT_NOTIFICATION_ASKS_THE_SYSTEM,
            SHOWN,
        ],
        NotificationRejection::PermissionRefused => &[
            super::NOTIFICATION_REFUSED,
            super::COMMON_THE_NEXT_NOTIFICATION_ASKS_THE_SYSTEM,
            SHOWN,
        ],
        NotificationRejection::TargetUnknown => &[
            super::NOTIFICATION_UNKNOWN_PLACE,
            super::COMMON_THE_NEXT_NOTIFICATION_ASKS_THE_SYSTEM,
            SHOWN,
        ],
        NotificationRejection::LockUnavailable => &[
            super::NOTIFICATION_LOCK_UNAVAILABLE,
            super::COMMON_THE_NEXT_NOTIFICATION_ASKS_THE_SYSTEM,
            SHOWN,
        ],
    }
}

pub const ABOUT_SHORTCUT: About =
    [super::ABOUT_SHORTCUT_WHAT, super::ABOUT_SHORTCUT_CHANGE, super::ABOUT_SHORTCUT_DEFAULT];

pub const ABOUT_SYNTAX_COLOR: About = [
    super::ABOUT_SYNTAX_COLOR_WHAT,
    super::ABOUT_SYNTAX_COLOR_CHANGE,
    super::ABOUT_SYNTAX_COLOR_DEFAULT,
];

pub const ABOUT_ECOSYSTEM: About =
    [super::ABOUT_ECOSYSTEM_WHAT, super::ABOUT_ECOSYSTEM_CHANGE, super::COMMON_ON_BY_DEFAULT];

pub const ABOUT_GROUP_SPACE: About = [
    super::ABOUT_GROUP_SPACE_WHAT,
    super::ABOUT_GROUP_SPACE_CHANGE,
    super::ABOUT_GROUP_SPACE_DEFAULT,
];

pub const ABOUT_ROW_AGENT_MAILBOX: About = [
    super::ABOUT_ROW_AGENT_MAILBOX_WHAT,
    super::ABOUT_ROW_AGENT_MAILBOX_CHANGE,
    super::ABOUT_ROW_AGENT_MAILBOX_DEFAULT,
];
