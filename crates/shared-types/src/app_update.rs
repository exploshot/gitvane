#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppUpdatePreferences {
    pub automatic: bool,
    pub skipped_version: Option<String>,
    pub last_checked: Option<i64>,
}

impl Default for AppUpdatePreferences {
    fn default() -> Self {
        Self { automatic: true, skipped_version: None, last_checked: None }
    }
}
