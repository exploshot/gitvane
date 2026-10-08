#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type,
)]
#[serde(rename_all = "camelCase")]
pub enum SurfaceDensity {
    #[default]
    Comfortable,
    Compact,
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
    Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type,
)]
#[serde(rename_all = "camelCase", default)]
pub struct GeneralSettings {
    pub restore_session_on_launch: bool,
}

#[derive(
    Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type,
)]
#[serde(rename_all = "camelCase", default)]
pub struct AppearanceSettings {
    pub density: SurfaceDensity,
    pub theme: AppearanceTheme,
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

/// Provider identity only. Credentials, review bodies and cached permissions are never persisted.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceReview {
    pub connection_id: String,
    pub remote_id: String,
    pub full_path: String,
    pub number: u64,
}
