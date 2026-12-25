#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppUpdatePreferences {
    pub skipped_version: Option<String>,
    pub last_checked: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct VersionCheckSettings {
    pub automatic: bool,
}

impl Default for VersionCheckSettings {
    fn default() -> Self {
        Self { automatic: true }
    }
}

impl VersionCheckSettings {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}
