#![cfg(target_os = "linux")]
// see NGG-4180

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
    let stride = frame.stride.expect("wpe_buffer_shm_get_stride") as usize;
    assert!(stride >= frame.width as usize * 4, "stride must cover a full packed row");

    let pixels = frame.pixels.expect("wpe_buffer_import_to_pixels");
    let row = (frame.height / 2) as usize;
    let col = (frame.width / 2) as usize;
    let offset = row * stride + col * 4;
    let pixel = &pixels[offset..offset + 4];
    // Cairo CAIRO_FORMAT_ARGB32 (NGG-4180): host-endian 0xAARRGGBB, so a
    // little-endian capture stores BGRA bytes.
    assert_eq!(
        pixel,
        [0x00, 0x00, 0xFF, 0xFF],
        "opaque #ff0000 must be stored as BGRA bytes [B,G,R,A], got {pixel:?}"
    );
}
