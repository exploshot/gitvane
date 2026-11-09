use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct PullRequestOverrides {
    pub automatic_sync: Option<bool>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct FetchOverrides {
    pub prune: Option<bool>,
    pub tags: Option<bool>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct GitOverrides {
    pub fetch: FetchOverrides,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct RepositorySettings {
    pub structural_merge_enabled: Option<bool>,
    pub os_sandbox_agents_enabled: Option<bool>,
    pub pull_requests: PullRequestOverrides,
    pub git: GitOverrides,
}

impl RepositorySettings {
    pub fn structural_merge(&self) -> bool {
        self.structural_merge_enabled.is_none_or(|enabled| enabled)
    }

    pub fn os_sandbox_agents(&self) -> bool {
        self.os_sandbox_agents_enabled == Some(true)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase", deny_unknown_fields)]
pub enum RepositorySettingsOperation {
    Show,
    SetStructuralMergeEnabled(bool),
    SetOsSandboxAgentsEnabled(bool),
}
