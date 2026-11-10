use crate::settings_schema::{
    FETCH_PRUNE_KEY, FETCH_TAGS_KEY, OS_SANDBOX_AGENTS_DEFAULT, OS_SANDBOX_AGENTS_KEY,
    PULL_REQUESTS_AUTOMATIC_SYNC_KEY, STRUCTURAL_MERGE_DEFAULT, STRUCTURAL_MERGE_KEY,
    SettingDescriptor,
};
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
        self.structural_merge_enabled.map_or(STRUCTURAL_MERGE_DEFAULT, |enabled| enabled)
    }

    pub fn os_sandbox_agents(&self) -> bool {
        self.os_sandbox_agents_enabled.map_or(OS_SANDBOX_AGENTS_DEFAULT, |enabled| enabled)
    }

    pub fn toggle(&self, key: &str) -> Option<bool> {
        let stored = match key {
            STRUCTURAL_MERGE_KEY => self.structural_merge_enabled,
            OS_SANDBOX_AGENTS_KEY => self.os_sandbox_agents_enabled,
            PULL_REQUESTS_AUTOMATIC_SYNC_KEY => self.pull_requests.automatic_sync,
            FETCH_PRUNE_KEY => self.git.fetch.prune,
            FETCH_TAGS_KEY => self.git.fetch.tags,
            _ => return None,
        };
        stored.or_else(|| SettingDescriptor::repository_toggle_default(key))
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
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
    pub fn set(key: &str, enabled: bool) -> Option<Self> {
        match key {
            STRUCTURAL_MERGE_KEY => Some(Self::SetStructuralMergeEnabled(enabled)),
            OS_SANDBOX_AGENTS_KEY => Some(Self::SetOsSandboxAgentsEnabled(enabled)),
            PULL_REQUESTS_AUTOMATIC_SYNC_KEY => Some(Self::SetPullRequestsAutomaticSync(enabled)),
            FETCH_PRUNE_KEY => Some(Self::SetFetchPrune(enabled)),
            FETCH_TAGS_KEY => Some(Self::SetFetchTags(enabled)),
            _ => None,
        }
    }
}
