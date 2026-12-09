use crate::settings_id::SettingId;
use crate::settings_schema::{
    OS_SANDBOX_AGENTS_DEFAULT, STRUCTURAL_MERGE_DEFAULT, SettingDescriptor,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct PullRequestOverrides {
    pub automatic_sync: Option<bool>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct FetchOverrides {
    pub prune: Option<bool>,
    pub tags: Option<bool>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct GitOverrides {
    pub fetch: FetchOverrides,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct RepositorySettings {
    pub structural_merge_enabled: Option<bool>,
    pub os_sandbox_agents_enabled: Option<bool>,
    pub pull_requests: PullRequestOverrides,
    pub git: GitOverrides,
}

impl RepositorySettings {
    pub fn structural_merge(&self) -> bool {
        self.structural_merge_enabled.or(Some(STRUCTURAL_MERGE_DEFAULT)) == Some(true)
    }

    pub fn os_sandbox_agents(&self) -> bool {
        self.os_sandbox_agents_enabled.or(Some(OS_SANDBOX_AGENTS_DEFAULT)) == Some(true)
    }

    pub fn toggle(&self, id: SettingId) -> Option<bool> {
        let stored = match id {
            SettingId::StructuralMerge => self.structural_merge_enabled,
            SettingId::OsSandboxAgents => self.os_sandbox_agents_enabled,
            SettingId::PullRequestsAutomaticSync => self.pull_requests.automatic_sync,
            SettingId::FetchPrune => self.git.fetch.prune,
            SettingId::FetchTags => self.git.fetch.tags,
            _ => return None,
        };
        stored.or_else(|| SettingDescriptor::repository_toggle_default(id))
    }

    pub fn apply(&mut self, operation: RepositorySettingsOperation) {
        match operation {
            RepositorySettingsOperation::Show => {}
            RepositorySettingsOperation::SetStructuralMergeEnabled(enabled) => {
                self.structural_merge_enabled = Some(enabled);
            }
            RepositorySettingsOperation::SetOsSandboxAgentsEnabled(enabled) => {
                self.os_sandbox_agents_enabled = Some(enabled);
            }
            RepositorySettingsOperation::SetPullRequestsAutomaticSync(enabled) => {
                self.pull_requests.automatic_sync = Some(enabled);
            }
            RepositorySettingsOperation::SetFetchPrune(enabled) => {
                self.git.fetch.prune = Some(enabled);
            }
            RepositorySettingsOperation::SetFetchTags(enabled) => {
                self.git.fetch.tags = Some(enabled);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase", deny_unknown_fields)]
pub enum RepositorySettingsOperation {
    Show,
    SetStructuralMergeEnabled(bool),
    SetOsSandboxAgentsEnabled(bool),
    SetPullRequestsAutomaticSync(bool),
    SetFetchPrune(bool),
    SetFetchTags(bool),
}

impl RepositorySettingsOperation {
    pub fn set(id: SettingId, enabled: bool) -> Option<Self> {
        match id {
            SettingId::StructuralMerge => Some(Self::SetStructuralMergeEnabled(enabled)),
            SettingId::OsSandboxAgents => Some(Self::SetOsSandboxAgentsEnabled(enabled)),
            SettingId::PullRequestsAutomaticSync => {
                Some(Self::SetPullRequestsAutomaticSync(enabled))
            }
            SettingId::FetchPrune => Some(Self::SetFetchPrune(enabled)),
            SettingId::FetchTags => Some(Self::SetFetchTags(enabled)),
            _ => None,
        }
    }
}
