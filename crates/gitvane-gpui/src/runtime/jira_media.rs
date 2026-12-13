use super::{RepositoryRuntime, RuntimeFuture, run_read_on};
use gpui::RenderImage;
use image::{Frame, ImageFormat, ImageReader, Limits, RgbaImage};
use shared_errors::{Error, Result};
use shared_types::TrackerConnection;
use std::io::{Cursor, Seek, Write};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::sync::{Semaphore, mpsc};

const IMAGE_BYTES: usize = 16 * 1024 * 1024;
const VIDEO_BYTES: usize = 64 * 1024 * 1024;
const MAX_SIDE: u32 = 8192;
const MAX_PIXELS: u64 = 20_000_000;
const DISPLAY_SIDE: u32 = 2048;
const WIDTH: u32 = 960;
const HEIGHT: u32 = 540;
const FPS: u32 = 15;
const FRAME_TIMEOUT: Duration = Duration::from_secs(15);
static IMAGES: Semaphore = Semaphore::const_new(2);
static VIDEOS: Semaphore = Semaphore::const_new(1);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Media {
    Image,
    Video,
}

impl Media {
    pub fn classify(name: &str, size: u64) -> Option<Self> {
        let kind = match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
            "jpg" | "jpeg" | "png" | "gif" | "webp" => Self::Image,
            "mp4" | "mov" | "m4v" | "webm" | "mkv" => Self::Video,
            _ => return None,
        };
        (size <= kind.limit() as u64).then_some(kind)
    }

    fn limit(self) -> usize {
        match self {
            Self::Image => IMAGE_BYTES,
            Self::Video => VIDEO_BYTES,
        }
    }
}

type Frames = mpsc::Sender<Arc<RenderImage>>;

impl RepositoryRuntime {
    pub(crate) fn jira_media(
        &self,
        connection: TrackerConnection,
        id: String,
        kind: Media,
        frames: Frames,
    ) -> RuntimeFuture<()> {
        let intake = self.issue_intake();
        run_read_on(&self.handle, async move {
            let permits = if kind == Media::Image { &IMAGES } else { &VIDEOS };
            let _slot = permits.acquire().await.map_err(|_| unavailable())?;
            let bytes = intake?.jira_attachment(connection, id, kind.limit()).await?;
            match kind {
                Media::Image => {
                    let frame = tokio::task::spawn_blocking(move || decode_image(bytes))
                        .await
                        .map_err(|_| unavailable())??;
                    frames.send(frame).await.map_err(|_| unavailable())
                }
                Media::Video => play(bytes, frames).await,
            }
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
    let mut pixels = if width.max(height) > DISPLAY_SIDE {
        image.thumbnail(DISPLAY_SIDE, DISPLAY_SIDE).into_rgba8()
    } else {
        image.into_rgba8()
    };
    for pixel in pixels.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Ok(frame(pixels))
}

async fn play(bytes: Vec<u8>, frames: Frames) -> Result<()> {
    let input = tokio::task::spawn_blocking(move || -> std::io::Result<_> {
        let mut file = tempfile::tempfile()?;
        file.write_all(&bytes)?;
        file.rewind()?;
        Ok(file)
    })
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| unavailable())?;
    let filter = format!(
        "fps={FPS},scale={WIDTH}:{HEIGHT}:force_original_aspect_ratio=decrease,pad={WIDTH}:{HEIGHT}:(ow-iw)/2:(oh-ih)/2"
    );
    let mut decoder = tokio::process::Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "error",
            "-protocol_whitelist",
            "fd",
            "-format_whitelist",
            "mov,matroska,webm",
            "-threads",
            "2",
            "-i",
            "fd:",
            "-an",
            "-vf",
            &filter,
            "-pix_fmt",
            "bgra",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .stdin(Stdio::from(input))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| unavailable())?;
    let mut output = decoder.stdout.take().ok_or_else(unavailable)?;
    let mut clock = tokio::time::interval(Duration::from_secs(1) / FPS);
    clock.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut displayed = false;
    loop {
        let mut pixels = RgbaImage::new(WIDTH, HEIGHT);
        let read = tokio::time::timeout(FRAME_TIMEOUT, output.read_exact(pixels.as_mut()))
            .await
            .map_err(|_| unavailable())?;
        if let Err(error) = read {
            if displayed
                && error.kind() == std::io::ErrorKind::UnexpectedEof
                && tokio::time::timeout(FRAME_TIMEOUT, decoder.wait())
                    .await
                    .map_err(|_| unavailable())?
                    .map_err(|_| unavailable())?
                    .success()
            {
                return Ok(());
            }
            return Err(unavailable());
        }
        clock.tick().await;
        frames.send(frame(pixels)).await.map_err(|_| unavailable())?;
        displayed = true;
    }
}
