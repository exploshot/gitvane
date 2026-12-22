use std::io::Cursor;

use image::{ImageFormat, ImageReader, Limits};
use reqwest::{Response, StatusCode, header::CONTENT_TYPE};
use shared_errors::{Error, Result};
use tokio::sync::Semaphore;

use crate::transport::MAX_RESPONSE_BYTES;
use crate::wire;

pub(crate) const MAX_URL_BYTES: usize = 2048;
const RETRYABLE_STATUSES: [StatusCode; 2] =
    [StatusCode::REQUEST_TIMEOUT, StatusCode::TOO_MANY_REQUESTS];
const PNG_CONTENT_TYPE: &str = "image/png";
const JPEG_CONTENT_TYPE: &str = "image/jpeg";
const MAX_DIMENSION: u32 = 8_192;
const MAX_ALLOCATION: u64 = 32 * 1024 * 1024;
const MAX_CONCURRENT_DECODES: usize = 2;
const INVALID_IMAGE: &str = "Description image is not a supported or decodable image";
const DECODE_UNFINISHED: &str = "Description image decoding did not complete";

static DECODE_PERMITS: Semaphore = Semaphore::const_new(MAX_CONCURRENT_DECODES);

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
    response: Response,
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
    let bytes = bounded_body(response, limit, subject, fail).await?;
    Ok(DownloadedImage { format, bytes })
}

pub(crate) async fn bounded_body(
    mut response: Response,
    limit: usize,
    subject: &str,
    fail: fn(&str) -> Error,
) -> std::result::Result<Vec<u8>, DownloadError> {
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
    Ok(bytes)
}

pub(crate) async fn description_png(bytes: Vec<u8>) -> Result<Vec<u8>> {
    let permit = DECODE_PERMITS.acquire().await.map_err(|_| wire::invalid(DECODE_UNFINISHED))?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        normalize(&bytes)
    })
    .await
    .map_err(|_| wire::invalid(DECODE_UNFINISHED))?
}

fn normalize(bytes: &[u8]) -> Result<Vec<u8>> {
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(wire::invalid(INVALID_IMAGE));
    }
    let format = image::guess_format(bytes).map_err(undecodable)?;
    if !matches!(
        format,
        ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP
    ) {
        return Err(wire::invalid(INVALID_IMAGE));
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_ALLOCATION);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let image = reader.decode().map_err(undecodable)?;
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, ImageFormat::Png).map_err(undecodable)?;
    Ok(png.into_inner())
}

fn undecodable(error: image::ImageError) -> Error {
    wire::invalid(&format!("{INVALID_IMAGE}: {error}"))
}
