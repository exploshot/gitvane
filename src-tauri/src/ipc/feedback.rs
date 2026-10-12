use base64::{Engine, engine::general_purpose::STANDARD};
use shared_errors::Error;
use shared_types::{
    FeedbackAttachment, FeedbackAttachmentKind, FeedbackDraft, FeedbackKind, FeedbackLogPreview,
    FeedbackReceipt,
};

use crate::error::IpcError;

const SNAPSHOT_TIMEOUT_SECONDS: u64 = 10;
const SNAPSHOT_UNAVAILABLE: &str = "webview snapshot did not complete";
const SNAPSHOT_CAPTURE_FAILED: &str = "native webview snapshot failed";
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
const SNAPSHOT_UNSUPPORTED: &str = "view screenshot";

#[tauri::command]
#[specta::specta]
pub async fn get_feedback_kinds() -> Result<Vec<FeedbackKind>, IpcError> {
    gitvane_core::feedback::kinds().await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn submit_feedback(draft: FeedbackDraft) -> Result<FeedbackReceipt, IpcError> {
    gitvane_core::feedback::submit(draft).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn validate_feedback_image(
    file_name: String,
    data_base64: String,
) -> Result<FeedbackAttachment, IpcError> {
    if data_base64.len() > providers::feedback::FEEDBACK_MAX_BASE64_CHARS {
        return Err(Error::FeedbackAttachmentLimit { reason: "file size" }.into());
    }
    let bytes = STANDARD
        .decode(data_base64)
        .map_err(|_| Error::FeedbackAttachmentInvalid { reason: "base64 data" })?;
    providers::feedback::image_attachment(FeedbackAttachmentKind::UserImage, file_name, &bytes)
        .map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub fn get_feedback_log_preview() -> Result<FeedbackLogPreview, IpcError> {
    gitvane_core::feedback_log::preview().map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn capture_feedback_view(
    webview: tauri::Webview,
) -> Result<FeedbackAttachment, IpcError> {
    let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
    webview
        .with_webview(move |platform| {
            #[cfg(target_os = "macos")]
            capture_macos(platform, sender);
            #[cfg(target_os = "linux")]
            capture_linux(platform, sender);
            #[cfg(not(any(target_os = "macos", target_os = "linux")))]
            {
                let _ = platform;
                let _ = sender
                    .try_send(Err(Error::FeedbackUnsupported { feature: SNAPSHOT_UNSUPPORTED }));
            }
        })
        .map_err(|_| Error::FeedbackSnapshotFailed { reason: SNAPSHOT_CAPTURE_FAILED })?;
    let bytes = tokio::time::timeout(
        std::time::Duration::from_secs(SNAPSHOT_TIMEOUT_SECONDS),
        receiver.recv(),
    )
    .await
    .map_err(|_| Error::FeedbackSnapshotFailed { reason: SNAPSHOT_UNAVAILABLE })?
    .ok_or(Error::FeedbackSnapshotFailed { reason: SNAPSHOT_UNAVAILABLE })??;
    providers::feedback::view_attachment(&bytes).map_err(IpcError::from)
}

#[cfg(target_os = "macos")]
fn capture_macos(
    platform: tauri::webview::PlatformWebview,
    sender: tokio::sync::mpsc::Sender<shared_errors::Result<Vec<u8>>>,
) {
    use objc2::AnyThread;
    use objc2::runtime::AnyObject;
    use objc2_app_kit::{
        NSBitmapImageFileType, NSBitmapImageRep, NSBitmapImageRepPropertyKey, NSImage,
    };
    use objc2_foundation::NSDictionary;
    use objc2_web_kit::WKWebView;

    unsafe {
        let view: &WKWebView = &*platform.inner().cast();
        let callback = block2::RcBlock::new(
            move |image: *mut NSImage, error: *mut objc2_foundation::NSError| {
                let result = if image.is_null() || !error.is_null() {
                    Err(Error::FeedbackSnapshotFailed { reason: SNAPSHOT_CAPTURE_FAILED })
                } else {
                    let image = &*image;
                    let data = image
                        .TIFFRepresentation()
                        .ok_or(Error::FeedbackSnapshotFailed { reason: SNAPSHOT_CAPTURE_FAILED });
                    data.and_then(|data| {
                        let bitmap =
                            NSBitmapImageRep::initWithData(NSBitmapImageRep::alloc(), &data)
                                .ok_or(Error::FeedbackSnapshotFailed {
                                    reason: SNAPSHOT_CAPTURE_FAILED,
                                })?;
                        let properties =
                            NSDictionary::<NSBitmapImageRepPropertyKey, AnyObject>::new();
                        let png = bitmap
                            .representationUsingType_properties(
                                NSBitmapImageFileType::PNG,
                                &properties,
                            )
                            .ok_or(Error::FeedbackSnapshotFailed {
                                reason: SNAPSHOT_CAPTURE_FAILED,
                            })?;
                        Ok(png.to_vec())
                    })
                };
                let _ = sender.try_send(result);
            },
        );
        view.takeSnapshotWithConfiguration_completionHandler(None, &callback);
    }
}

#[cfg(target_os = "linux")]
fn capture_linux(
    platform: tauri::webview::PlatformWebview,
    sender: tokio::sync::mpsc::Sender<shared_errors::Result<Vec<u8>>>,
) {
    use webkit2gtk::{SnapshotOptions, SnapshotRegion, WebViewExt};
    platform.inner().snapshot(
        SnapshotRegion::Visible,
        SnapshotOptions::NONE,
        None::<&webkit2gtk::gio::Cancellable>,
        move |snapshot| {
            let result = snapshot
                .map_err(|_| Error::FeedbackSnapshotFailed { reason: SNAPSHOT_CAPTURE_FAILED })
                .and_then(|surface| {
                    let mut png = Vec::new();
                    surface.write_to_png(&mut png).map_err(|_| Error::FeedbackSnapshotFailed {
                        reason: SNAPSHOT_CAPTURE_FAILED,
                    })?;
                    Ok(png)
                });
            let _ = sender.try_send(result);
        },
    );
}
