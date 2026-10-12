#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum FeedbackReporter {
    Anonymous,
    Named { email: String },
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackDraft {
    pub reporter: FeedbackReporter,
    pub summary: String,
    pub description: String,
    pub kind_id: String,
    #[serde(default)]
    pub attachments: Vec<FeedbackAttachment>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackKind {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackReceipt {
    pub issue_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum FeedbackAttachmentKind {
    ViewScreenshot,
    UserImage,
    Logs,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackAttachment {
    pub kind: FeedbackAttachmentKind,
    pub file_name: String,
    pub content_type: String,
    pub data_base64: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackLogPreview {
    pub text: String,
    pub attachment: FeedbackAttachment,
}
