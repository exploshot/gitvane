#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangelogEntry {
    pub oid: String,
    pub subject: String,
    pub breaking: bool,
    pub breaking_note: Option<String>,
    pub ticket_keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangelogGroup {
    pub kind: String,
    pub scope: Option<String>,
    pub commits: Vec<ChangelogEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChangelogReport {
    pub from_ref: String,
    pub to_ref: String,
    pub groups: Vec<ChangelogGroup>,
    pub breaking_changes: Vec<ChangelogEntry>,
    pub markdown: String,
}
