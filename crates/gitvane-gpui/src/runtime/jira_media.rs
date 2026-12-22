use super::{RepositoryRuntime, RuntimeFuture, run_read_on};
use gpui::RenderImage;
use image::{Frame, ImageFormat, ImageReader, Limits, RgbaImage};
use shared_errors::{Error, Result};
use shared_types::TrackerConnection;
use std::io::Cursor;
use std::sync::Arc;
use tokio::sync::Semaphore;

const IMAGE_BYTES: usize = 16 * 1024 * 1024;
const MAX_SIDE: u32 = 8192;
const MAX_PIXELS: u64 = 20_000_000;
const DISPLAY_SIDE: u32 = 2048;
static IMAGES: Semaphore = Semaphore::const_new(2);

pub fn previewable(name: &str, size: u64) -> bool {
    let image = name.rsplit_once('.').is_some_and(|(_, extension)| {
        matches!(extension.to_ascii_lowercase().as_str(), "jpg" | "jpeg" | "png" | "gif" | "webp")
    });
    image && size <= IMAGE_BYTES as u64
}

impl RepositoryRuntime {
    pub(crate) fn jira_media(
        &self,
        connection: TrackerConnection,
        id: String,
    ) -> RuntimeFuture<Arc<RenderImage>> {
        let intake = self.issue_intake();
        run_read_on(&self.handle, async move {
            let _slot = IMAGES.acquire().await.map_err(|_| unavailable())?;
            let bytes = intake?.jira_attachment(connection, id, IMAGE_BYTES).await?;
            tokio::task::spawn_blocking(move || decode_image(bytes))
                .await
                .map_err(|_| unavailable())?
        })
    }
}

fn unavailable() -> Error {
    Error::Validation { reason: "Jira attachment preview unavailable".into() }
}

fn frame(image: RgbaImage) -> Arc<RenderImage> {
    Arc::new(RenderImage::new(vec![Frame::new(image)]))
}

pub fn decode_image(bytes: Vec<u8>) -> Result<Arc<RenderImage>> {
    decode_image_within(bytes, DISPLAY_SIDE)
}

pub(crate) fn decode_image_within(bytes: Vec<u8>, side: u32) -> Result<Arc<RenderImage>> {
    let format = image::guess_format(&bytes).map_err(|_| unavailable())?;
    if bytes.len() > IMAGE_BYTES
        || !matches!(
            format,
            ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::Gif | ImageFormat::WebP
        )
    {
        return Err(unavailable());
    }
    let (width, height) = ImageReader::with_format(Cursor::new(&bytes), format)
        .into_dimensions()
        .map_err(|_| unavailable())?;
    if u64::from(width) * u64::from(height) > MAX_PIXELS || width == 0 || height == 0 {
        return Err(unavailable());
    }
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_PIXELS * 8);
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(limits);
    let image = reader.decode().map_err(|_| unavailable())?;
    let mut pixels = if width.max(height) > side {
        image.thumbnail(side, side).into_rgba8()
    } else {
        image.into_rgba8()
    };
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Ok(frame(pixels))
}
