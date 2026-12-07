use std::path::Path;

use shared_errors::{Error, Result};
use shared_types::{
    FeedbackAttachment, FeedbackAttachmentKind, FeedbackDraft, FeedbackKind, FeedbackLogPreview,
    FeedbackReceipt,
};

const FILE_NAME_INVALID: &str = "attachment file name is invalid";
const FILE_READ_FAILED: &str = "attachment file could not be read";

pub async fn kinds() -> Result<Vec<FeedbackKind>> {
    providers::feedback::feedback_kinds().await
}

pub async fn submit(draft: FeedbackDraft) -> Result<FeedbackReceipt> {
    providers::feedback::submit_feedback(draft).await
}

pub fn image_from_file(path: &Path) -> Result<FeedbackAttachment> {
    let metadata = std::fs::metadata(path)
        .map_err(|_| Error::FeedbackAttachmentInvalid { reason: FILE_READ_FAILED })?;
    if metadata.len() > providers::feedback::FEEDBACK_MAX_FILE_BYTES as u64 {
        return Err(Error::FeedbackAttachmentLimit { reason: "file size" });
    }
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(Error::FeedbackAttachmentInvalid { reason: FILE_NAME_INVALID })?;
    let bytes = std::fs::read(path)
        .map_err(|_| Error::FeedbackAttachmentInvalid { reason: FILE_READ_FAILED })?;
    providers::feedback::image_attachment(
        FeedbackAttachmentKind::UserImage,
        file_name.to_owned(),
        &bytes,
    )
}

pub async fn view_from_rgba(
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    scale_factor: f32,
) -> Result<FeedbackAttachment> {
    providers::feedback::view_attachment_from_rgba(width, height, pixels, scale_factor).await
}

pub fn log_preview() -> Result<FeedbackLogPreview> {
    crate::feedback_log::prepare_preview()?;
    crate::feedback_log::preview()
}
