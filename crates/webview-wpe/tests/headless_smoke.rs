#![cfg(target_os = "linux")]
// see NGG-4180

use std::time::{Duration, Instant};
use webview_wpe::{Display, View};

const VIEW_WIDTH: i32 = 64;
const VIEW_HEIGHT: i32 = 64;
const FRAME_TIMEOUT: Duration = Duration::from_secs(20);
const BYTES_PER_PIXEL: usize = 4;
// Cairo CAIRO_FORMAT_ARGB32 (NGG-4180): host-endian 0xAARRGGBB, so a
// little-endian capture stores BGRA bytes.
const RED_BGRA: [u8; BYTES_PER_PIXEL] = [0x00, 0x00, 0xFF, 0xFF];
const RED_FIXTURE: &str = "<html><body style=\"margin:0;background:#ff0000;\"></body></html>";

#[test]
fn headless_red_fixture_renders_a_red_pixel() {
    let display = Display::new_headless().expect("headless WPEDisplay");
    let view = View::new(&display).expect("WebKitWebView bound to the headless display");
    view.resize(VIEW_WIDTH, VIEW_HEIGHT).expect("toplevel resize");
    view.load_html(RED_FIXTURE, None).expect("load_html");

    let deadline = Instant::now() + FRAME_TIMEOUT;
    let mut pixel = centre_pixel(&view, deadline);
    while pixel != RED_BGRA && Instant::now() < deadline {
        pixel = centre_pixel(&view, deadline);
    }
    assert_eq!(pixel, RED_BGRA, "opaque #ff0000 must be stored as BGRA bytes");
}

fn centre_pixel(view: &View, deadline: Instant) -> [u8; BYTES_PER_PIXEL] {
    let remaining = deadline.saturating_duration_since(Instant::now());
    let frame = view.pump_until_frame(remaining).expect("buffer-rendered frame");
    assert_eq!((frame.width, frame.height), (VIEW_WIDTH, VIEW_HEIGHT));
    let pixels = frame.pixels.expect("wpe_buffer_import_to_pixels");
    let row = (frame.height / 2) as usize;
    let col = (frame.width / 2) as usize;
    let offset = row * pixels.stride + col * BYTES_PER_PIXEL;
    pixels.bytes[offset..offset + BYTES_PER_PIXEL].try_into().expect("one pixel")
}
