#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type,
)]
#[serde(rename_all = "camelCase")]
pub enum SurfaceDensity {
    #[default]
    Comfortable,
    Compact,
    Spacious,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type,
)]
#[serde(rename_all = "camelCase")]
pub enum AppearanceTheme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type,
)]
#[serde(rename_all = "camelCase")]
pub enum AppearanceAccent {
    #[default]
    Violet,
    Blue,
    Teal,
    Rose,
    Amber,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type,
)]
#[serde(rename_all = "camelCase")]
pub enum ContentWidth {
    #[default]
    Fluid,
    Readable,
}

pub const MIN_UI_FONT_SIZE_PX: u8 = 12;
pub const MAX_UI_FONT_SIZE_PX: u8 = 18;
pub const DEFAULT_UI_FONT_SIZE_PX: u8 = 13;

const fn default_ui_font_size_px() -> u8 {
    DEFAULT_UI_FONT_SIZE_PX
}

#[derive(
    Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type,
)]
#[serde(rename_all = "camelCase", default)]
pub struct GeneralSettings {
    pub restore_session_on_launch: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default)]
pub struct AppearanceSettings {
    pub density: SurfaceDensity,
    pub theme: AppearanceTheme,
    pub accent: AppearanceAccent,
    #[serde(default = "default_ui_font_size_px")]
    pub font_size_px: u8,
    pub content_width: ContentWidth,
}

impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            density: SurfaceDensity::default(),
            theme: AppearanceTheme::default(),
            accent: AppearanceAccent::default(),
            font_size_px: DEFAULT_UI_FONT_SIZE_PX,
            content_width: ContentWidth::default(),
        }
    }
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type,
)]
#[serde(rename_all = "camelCase")]
pub enum BranchIntegrationDefault {
    #[default]
    FastForwardOrMerge,
    Merge,
    Rebase,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct BranchIntegrationSettings {
    pub default_operation: BranchIntegrationDefault,
    pub show_choice_menu: bool,
}

impl Default for BranchIntegrationSettings {
    fn default() -> Self {
        Self {
            default_operation: BranchIntegrationDefault::FastForwardOrMerge,
            show_choice_menu: true,
        }
    }
}

pub const MIN_CONCURRENT_AGENTS: u32 = 1;
pub const MAX_CONCURRENT_AGENTS: u32 = 16;
pub const DEFAULT_CONCURRENT_AGENTS: u32 = 4;
pub const MIN_AGENT_VCPUS: u8 = 1;
pub const MAX_AGENT_VCPUS: u8 = 8;
pub const DEFAULT_AGENT_VCPUS: u8 = 2;
pub const MIN_AGENT_MEMORY_BYTES: u64 = 512 * 1024 * 1024;
pub const MAX_AGENT_MEMORY_BYTES: u64 = 8 * 1024 * 1024 * 1024;
pub const DEFAULT_AGENT_MEMORY_BYTES: u64 = 1024 * 1024 * 1024;
pub const MIN_AGENT_RUNTIME_SECONDS: u64 = 1;
pub const MAX_AGENT_RUNTIME_SECONDS: u64 = 24 * 60 * 60;
pub const DEFAULT_AGENT_RUNTIME_SECONDS: u64 = 3600;
pub const MIN_AGENT_OUTPUT_BYTES: u64 = 1;
pub const MAX_AGENT_OUTPUT_BYTES: u64 = 1024 * 1024 * 1024;
pub const DEFAULT_AGENT_OUTPUT_BYTES: u64 = 64 * 1024 * 1024;

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type,
)]
#[serde(rename_all = "camelCase")]
pub enum AgentCli {
    #[default]
    Codex,
    ClaudeCode,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct AgentsSettings {
    pub reviewer_cli: AgentCli,
    pub feature_cli: AgentCli,
    pub conflict_cli: AgentCli,
    pub max_concurrent_agents: u32,
}

impl Default for AgentsSettings {
    fn default() -> Self {
        Self {
            reviewer_cli: AgentCli::Codex,
            feature_cli: AgentCli::Codex,
            conflict_cli: AgentCli::Codex,
            max_concurrent_agents: DEFAULT_CONCURRENT_AGENTS,
        }
    }
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type,
)]
#[serde(rename_all = "camelCase")]
pub enum IsolationBackendPreference {
    #[default]
    MicroVm,
}

#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type,
)]
#[serde(rename_all = "camelCase")]
pub enum AgentNetworkPolicy {
    Off,
    #[default]
    Allowlist,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct SandboxingSettings {
    pub isolation_backend: IsolationBackendPreference,
    pub network_policy: AgentNetworkPolicy,
    pub cpu_count: u8,
    pub memory_bytes: u64,
    pub runtime_seconds: u64,
    pub output_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct AgentSettingsStatus {
    pub codex_installed: bool,
    pub claude_code_installed: bool,
    pub effective_backend: Option<crate::agent_runtime::IsolationClass>,
    pub fallback_reason: Option<shared_errors::MicroVmRefusal>,
    pub mcp_endpoint_enabled: bool,
    pub mcp_endpoint_address: Option<String>,
}

impl Default for SandboxingSettings {
    fn default() -> Self {
        Self {
            isolation_backend: IsolationBackendPreference::MicroVm,
            network_policy: AgentNetworkPolicy::Allowlist,
            cpu_count: DEFAULT_AGENT_VCPUS,
            memory_bytes: DEFAULT_AGENT_MEMORY_BYTES,
            runtime_seconds: DEFAULT_AGENT_RUNTIME_SECONDS,
            output_bytes: DEFAULT_AGENT_OUTPUT_BYTES,
        }
    }
}

#[derive(
    Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type,
)]
#[serde(rename_all = "camelCase", default)]
pub struct AppSettings {
    pub general: GeneralSettings,
    pub appearance: AppearanceSettings,
    pub review_order: crate::review_order::ReviewOrderRules,
    pub dependency_insights: crate::dependency_insights::DependencyInsightSettings,
    pub branch_integration: BranchIntegrationSettings,
    #[serde(default)]
    pub agents: AgentsSettings,
    #[serde(default)]
    pub sandboxing: SandboxingSettings,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct StoreIdentity {
    pub file_name: String,
    pub schema_version: u32,
    pub commit_graph_cache_rows: u64,
    pub worktree_view_state_rows: u64,
    pub app_settings_rows: u64,
    pub workspace_session_rows: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct ApplicationIdentity {
    pub name: String,
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceTab {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub repository_path: Option<String>,
    pub surface: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<WorkspaceReview>,
}

#[derive(
    Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type,
)]
#[serde(rename_all = "camelCase", default)]
pub struct WorkspaceSession {
    pub tabs: Vec<WorkspaceTab>,
    pub active_tab_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceReview {
    pub connection_id: String,
    pub remote_id: String,
    pub full_path: String,
    pub number: u64,
}
