use super::{timeout_snapshot, Screenshot, ScreenshotError};
use tauri::{Runtime, WebviewWindow};

#[cfg(target_os = "macos")]
const LOG_SCOPE: &str = "SCREENSHOT_MACOS";

/// macOS-specific screenshot implementation using WKWebView's takeSnapshot
///
/// This implementation captures only the visible viewport, not the full document.
/// It uses the native WKWebView takeSnapshot API to get a high-quality screenshot.
pub async fn capture_viewport<R: Runtime>(
    window: &WebviewWindow<R>,
    display_name: String,
) -> Result<Screenshot, ScreenshotError> {
    #[cfg(target_os = "macos")]
    {
        use block2::RcBlock;
        use objc2_app_kit::NSImage;
        use objc2_foundation::NSError;
        use objc2_web_kit::{WKSnapshotConfiguration, WKWebView};
        use std::sync::{Arc, Mutex};
        use tokio::sync::oneshot;

        let (tx, rx) = oneshot::channel::<Result<Screenshot, ScreenshotError>>();
        let tx = Arc::new(Mutex::new(Some(tx)));

        if let Err(e) = crate::utils::prepare_window_for_screenshot(window) {
            crate::logging::mcp_log_error(LOG_SCOPE, &format!("Failed to prepare window: {e}"));
        }

        // Use Tauri's with_webview to access the platform-specific webview
        window
            .with_webview(move |webview| {
                unsafe {
                    // Get the WKWebView from Tauri's webview handle
                    let wkwebview: &WKWebView = &*(webview.inner() as *const _ as *const WKWebView);

                    // Create snapshot configuration (nil means capture visible viewport)
                    let config = WKSnapshotConfiguration::new();

                    // Create completion handler block
                    let tx_clone = tx.clone();
                    let handler = RcBlock::new(move |image: *mut NSImage, error: *mut NSError| {
                        let sender = match tx_clone.lock() {
                            Ok(mut sender) => sender.take(),
                            Err(poisoned) => poisoned.into_inner().take(),
                        };
                        if let Some(tx) = sender {
                            if !error.is_null() {
                                let err = &*error;
                                let desc = err.localizedDescription();
                                let error_string = desc.to_string();
                                crate::logging::mcp_log_error(
                                    LOG_SCOPE,
                                    &format!("takeSnapshot returned NSError: {error_string}"),
                                );
                                let _ = tx.send(Err(ScreenshotError::CaptureFailed(error_string)));
                            } else if !image.is_null() {
                                let img = &*image;
                                // Convert NSImage to PNG data
                                match convert_nsimage_to_png(img) {
                                    Ok(data) => {
                                        let _ = tx.send(Ok(Screenshot { data }));
                                    }
                                    Err(e) => {
                                        crate::logging::mcp_log_error(
                                            LOG_SCOPE,
                                            &format!("NSImage -> PNG conversion failed: {e}"),
                                        );
                                        let _ = tx.send(Err(e));
                                    }
                                }
                            } else {
                                crate::logging::mcp_log_error(
                                    LOG_SCOPE,
                                    "takeSnapshot completion handler received nil image and nil error",
                                );
                                let _ = tx.send(Err(ScreenshotError::CaptureFailed(
                                    "No image returned from snapshot".to_string(),
                                )));
                            }
                        }
                    });

                    // Take snapshot
                    wkwebview
                        .takeSnapshotWithConfiguration_completionHandler(Some(&config), &handler);
                }
            })
            .map_err(|e| {
                crate::logging::mcp_log_error(
                    LOG_SCOPE,
                    &format!("with_webview failed before scheduling takeSnapshot: {e}"),
                );
                ScreenshotError::CaptureFailed(format!("Failed to access webview: {e}"))
            })?;

        // Wait for result
        match timeout_snapshot(display_name, async {
            rx.await.map_err(|_| {
                ScreenshotError::CaptureFailed(
                    "takeSnapshot completion handler was canceled".to_string(),
                )
            })?
        })
        .await
        {
            Err(ScreenshotError::DisplayTimeout(display_name)) => {
                crate::logging::mcp_log_error(
                    LOG_SCOPE,
                    "Timed out waiting for takeSnapshot completion handler",
                );
                Err(ScreenshotError::DisplayTimeout(display_name))
            }
            result => result,
        }
    }

    #[cfg(not(target_os = "macos"))]
    {
        let _ = display_name;
        Err(ScreenshotError::PlatformUnsupported)
    }
}

#[cfg(target_os = "macos")]
unsafe fn convert_nsimage_to_png(
    image: &objc2_app_kit::NSImage,
) -> Result<Vec<u8>, ScreenshotError> {
    use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
    use objc2_foundation::NSDictionary;

    // Get TIFF representation
    let tiff_data = image.TIFFRepresentation().ok_or_else(|| {
        ScreenshotError::EncodeFailed("Failed to get TIFF representation".to_string())
    })?;

    // Create bitmap representation from TIFF data
    let bitmap = NSBitmapImageRep::imageRepWithData(&tiff_data).ok_or_else(|| {
        ScreenshotError::EncodeFailed("Failed to create bitmap representation".to_string())
    })?;

    // Convert to PNG
    let properties = NSDictionary::new();
    let png_data = bitmap
        .representationUsingType_properties(NSBitmapImageFileType::PNG, &properties)
        .ok_or_else(|| ScreenshotError::EncodeFailed("Failed to create PNG data".to_string()))?;

    // Convert NSData to Vec<u8>
    let length = png_data.len();
    let bytes = png_data.bytes();
    let data = std::slice::from_raw_parts(bytes.as_ptr(), length).to_vec();

    Ok(data)
}
