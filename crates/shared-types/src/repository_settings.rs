use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RepositorySettings {
    pub structural_merge_enabled: bool,
    pub os_sandbox_agents_enabled: bool,
}

impl Default for RepositorySettings {
    fn default() -> Self {
        Self { structural_merge_enabled: true, os_sandbox_agents_enabled: false }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase", deny_unknown_fields)]
pub enum RepositorySettingsOperation {
    Show,
    SetStructuralMergeEnabled(bool),
    SetOsSandboxAgentsEnabled(bool),
}
