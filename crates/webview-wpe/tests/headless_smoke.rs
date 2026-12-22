#![cfg(target_os = "linux")]
// NGG-4180: needs a WPE WebKit runtime (libWPEWebKit-2.0, WPEWebProcess,
// WPENetworkProcess, WPEGPUProcess) reachable at runtime. webview-wpe is
// excluded from the root workspace, so this only ever runs via
// `nix build .#webview-wpe` (nix/webview-wpe.nix checkPhase) or manually
// inside `nix develop .#webview`, both of which always provide WPE.

use std::time::Duration;
use webview_wpe::{Display, View};

const VIEW_WIDTH: i32 = 64;
const VIEW_HEIGHT: i32 = 64;
const FRAME_TIMEOUT: Duration = Duration::from_secs(20);
const RED_FIXTURE: &str = "<html><body style=\"margin:0;background:#ff0000;\"></body></html>";

#[test]
fn headless_red_fixture_renders_a_red_pixel() {
    let display = Display::new_headless().expect("headless WPEDisplay");
    let view = View::new(&display).expect("WebKitWebView bound to the headless display");
    view.resize(VIEW_WIDTH, VIEW_HEIGHT).expect("toplevel resize");
    view.load_html(RED_FIXTURE, None).expect("load_html");

    let frame = view.pump_until_frame(FRAME_TIMEOUT).expect("buffer-rendered frame");
    assert_eq!(frame.width, VIEW_WIDTH);
    assert_eq!(frame.height, VIEW_HEIGHT);
    assert_eq!(frame.pixels.len() % 4, 0, "pixel data must be a whole number of BGRA/ARGB pixels");
    assert!(!frame.pixels.is_empty(), "frame must carry imported pixel data");

    let center_pixel =
        (frame.height / 2) as usize * frame.width as usize + (frame.width / 2) as usize;
    let offset = center_pixel * 4;
    let pixel = &frame.pixels[offset..offset + 4];
    let full_channels = pixel.iter().filter(|byte| **byte == 0xFF).count();
    let zero_channels = pixel.iter().filter(|byte| **byte == 0x00).count();
    assert_eq!(
        (full_channels, zero_channels),
        (2, 2),
        "a solid, opaque #ff0000 background must carry exactly one full color \
         channel plus full alpha, and two zeroed channels: got {pixel:?}"
    );
}
