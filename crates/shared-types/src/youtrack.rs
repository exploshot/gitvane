#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct IssuePreviewDto {
    pub id: String,
    pub summary: String,
    pub state: String,
    pub priority: String,
    pub assignee: Option<String>,
    pub url: String,
    pub resolved: bool,
}
