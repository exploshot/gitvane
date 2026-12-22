use crate::settings_id::SettingId;
use crate::settings_schema::{STRUCTURAL_MERGE_DEFAULT, SettingDescriptor};
use serde::{Deserialize, Serialize};

const SETTINGS_TEXT_FIELDS: usize = 3;
const SETTINGS_BINARY_FIELDS: usize = 4;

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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct RepositorySettings {
    pub structural_merge_enabled: Option<bool>,
    #[serde(rename = "osSandboxAgentsEnabled", deserialize_with = "retired_isolation")]
    pub reserved_agent_isolation: Option<bool>,
    pub pull_requests: PullRequestOverrides,
    pub git: GitOverrides,
}

impl RepositorySettings {
    pub fn structural_merge(&self) -> bool {
        self.structural_merge_enabled.or(Some(STRUCTURAL_MERGE_DEFAULT)) == Some(true)
    }

    pub fn toggle(&self, id: SettingId) -> Option<bool> {
        let stored = match id {
            SettingId::StructuralMerge => self.structural_merge_enabled,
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
    SetPullRequestsAutomaticSync(bool),
    SetFetchPrune(bool),
    SetFetchTags(bool),
}

impl RepositorySettingsOperation {
    pub fn set(id: SettingId, enabled: bool) -> Option<Self> {
        match id {
            SettingId::StructuralMerge => Some(Self::SetStructuralMergeEnabled(enabled)),
            SettingId::PullRequestsAutomaticSync => {
                Some(Self::SetPullRequestsAutomaticSync(enabled))
            }
            SettingId::FetchPrune => Some(Self::SetFetchPrune(enabled)),
            SettingId::FetchTags => Some(Self::SetFetchTags(enabled)),
            _ => None,
        }
    }
}

fn retired_isolation<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<bool>, D::Error> {
    let human_readable = deserializer.is_human_readable();
    let value = Option::<bool>::deserialize(deserializer)?;
    Ok(if human_readable { None } else { value })
}

impl Serialize for RepositorySettings {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        let human_readable = serializer.is_human_readable();
        let count = if human_readable { SETTINGS_TEXT_FIELDS } else { SETTINGS_BINARY_FIELDS };
        let mut fields = serializer.serialize_struct("RepositorySettings", count)?;
        fields.serialize_field("structuralMergeEnabled", &self.structural_merge_enabled)?;
        if !human_readable {
            fields.serialize_field("reservedAgentIsolation", &self.reserved_agent_isolation)?;
        }
        fields.serialize_field("pullRequests", &self.pull_requests)?;
        fields.serialize_field("git", &self.git)?;
        fields.end()
    }
}
