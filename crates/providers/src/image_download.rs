use image::ImageFormat;
use reqwest::{Response, StatusCode, header::CONTENT_TYPE};
use shared_errors::Error;

pub(crate) const MAX_URL_BYTES: usize = 2048;
const RETRYABLE_STATUSES: [StatusCode; 2] =
    [StatusCode::REQUEST_TIMEOUT, StatusCode::TOO_MANY_REQUESTS];
const PNG_CONTENT_TYPE: &str = "image/png";
const JPEG_CONTENT_TYPE: &str = "image/jpeg";

pub(crate) struct DownloadedImage {
    pub(crate) format: ImageFormat,
    pub(crate) bytes: Vec<u8>,
}

pub(crate) enum DownloadError {
    Transport(Error),
    Rejected(Error),
}

impl DownloadError {
    pub(crate) fn into_error(self) -> Error {
        match self {
            Self::Transport(error) | Self::Rejected(error) => error,
        }
    }
}

pub(crate) async fn download_image(
    mut response: Response,
    limit: usize,
    subject: &str,
    fail: fn(&str) -> Error,
) -> std::result::Result<DownloadedImage, DownloadError> {
    let status = response.status();
    if status.is_server_error() || RETRYABLE_STATUSES.contains(&status) {
        return Err(DownloadError::Transport(fail(&format!("{subject} server failed"))));
    }
    if status != StatusCode::OK {
        return Err(DownloadError::Rejected(fail(&format!("{subject} request was refused"))));
    }
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .ok_or_else(|| DownloadError::Rejected(fail(&format!("{subject} content type missing"))))?
        .to_str()
        .map_err(|_| DownloadError::Rejected(fail(&format!("{subject} content type invalid"))))?;
    let format = match content_type.split(';').next().map(str::trim) {
        Some(PNG_CONTENT_TYPE) => ImageFormat::Png,
        Some(JPEG_CONTENT_TYPE) => ImageFormat::Jpeg,
        _ => {
            return Err(DownloadError::Rejected(fail(&format!(
                "{subject} format is not permitted"
            ))));
        }
    };
    if response.content_length().is_some_and(|length| length > limit as u64) {
        return Err(DownloadError::Rejected(fail(&format!("{subject} exceeds byte limit"))));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| DownloadError::Transport(fail(&format!("{subject} body failed"))))?
    {
        if chunk.len() > limit - bytes.len() {
            return Err(DownloadError::Rejected(fail(&format!("{subject} exceeds byte limit"))));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(DownloadedImage { format, bytes })
}
