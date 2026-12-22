// NGG-4180: headless WPE Platform FFI foundation. No element-API (NGG-4153)
// or GPUI-side wiring (NGG-4154) dependency; this crate only opens a
// headless WPEDisplay/WPEView, drives navigation, forwards input and
// hands out frames. Kept outside the Cargo workspace (own [workspace] in
// Cargo.toml) so a host without WPE WebKit still builds everything the
// workspace gate covers; see NGG-4180 for the decision.

mod sys;

use std::cell::RefCell;
use std::ffi::CString;
use std::fmt;
use std::os::raw::c_char;
use std::ptr;
use std::time::{Duration, Instant};

const PROPERTY_DISPLAY: &[u8] = b"display\0";
const SIGNAL_BUFFER_RENDERED: &[u8] = b"buffer-rendered\0";
const MAIN_LOOP_POLL_INTERVAL: Duration = Duration::from_millis(2);

#[derive(Debug)]
pub enum Error {
    NullPointer(&'static str),
    Rejected(&'static str),
    InvalidArgument(&'static str),
    Timeout(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NullPointer(what) => write!(formatter, "{what} returned null"),
            Error::Rejected(what) => write!(formatter, "{what} was rejected"),
            Error::InvalidArgument(what) => write!(formatter, "invalid argument: {what}"),
            Error::Timeout(what) => write!(formatter, "timed out waiting for {what}"),
        }
    }
}

impl std::error::Error for Error {}

pub struct Display {
    raw: *mut sys::WPEDisplay,
}

impl Display {
    pub fn new_headless() -> Result<Self, Error> {
        let raw = unsafe { sys::wpe_display_headless_new() };
        if raw.is_null() {
            return Err(Error::NullPointer("wpe_display_headless_new"));
        }
        Ok(Self { raw })
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        unsafe { sys::g_object_unref(self.raw as sys::gpointer) };
    }
}

pub struct DmaBufPlane {
    pub fd: i32,
    pub offset: u32,
    pub stride: u32,
}

impl Drop for DmaBufPlane {
    fn drop(&mut self) {
        if self.fd >= 0 {
            unsafe { libc::close(self.fd) };
        }
    }
}

pub struct DmaBufFrame {
    pub format: u32,
    pub modifier: u64,
    pub planes: Vec<DmaBufPlane>,
}

pub struct Frame {
    pub width: i32,
    pub height: i32,
    pub pixels: Vec<u8>,
    pub dmabuf: Option<DmaBufFrame>,
}

struct RenderedState {
    frame: RefCell<Option<Frame>>,
}

unsafe extern "C" fn on_buffer_rendered(
    _view: *mut sys::WPEView,
    buffer: *mut sys::WPEBuffer,
    user_data: sys::gpointer,
) {
    if buffer.is_null() || user_data.is_null() {
        return;
    }
    let width = unsafe { sys::wpe_buffer_get_width(buffer) };
    let height = unsafe { sys::wpe_buffer_get_height(buffer) };
    let pixels = unsafe { import_pixels(buffer) };
    let dmabuf = unsafe { dma_buf_frame(buffer) };
    let state = unsafe { &*(user_data as *const RenderedState) };
    if let Ok(mut slot) = state.frame.try_borrow_mut() {
        *slot = Some(Frame { width, height, pixels, dmabuf });
    }
}

unsafe fn import_pixels(buffer: *mut sys::WPEBuffer) -> Vec<u8> {
    let mut error: *mut sys::GError = ptr::null_mut();
    // wpe_buffer_import_to_pixels is (transfer none): the GBytes is owned by
    // `buffer`, not by us, so it must never be unref'd here.
    let bytes = unsafe { sys::wpe_buffer_import_to_pixels(buffer, &mut error) };
    if !error.is_null() {
        unsafe { sys::g_error_free(error) };
    }
    if bytes.is_null() {
        return Vec::new();
    }
    let mut size: sys::gsize = 0;
    let data = unsafe { sys::g_bytes_get_data(bytes, &mut size) };
    if data.is_null() || size == 0 {
        return Vec::new();
    }
    if size > (isize::MAX as sys::gsize) {
        return Vec::new();
    }
    unsafe { std::slice::from_raw_parts(data as *const u8, size) }.to_vec()
}

unsafe fn dma_buf_frame(buffer: *mut sys::WPEBuffer) -> Option<DmaBufFrame> {
    let is_dma_buf = unsafe {
        sys::g_type_check_instance_is_a(buffer as sys::gpointer, sys::wpe_buffer_dma_buf_get_type())
    };
    if is_dma_buf == sys::FALSE {
        return None;
    }
    let format = unsafe { sys::wpe_buffer_dma_buf_get_format(buffer) };
    let modifier = unsafe { sys::wpe_buffer_dma_buf_get_modifier(buffer) };
    let n_planes = unsafe { sys::wpe_buffer_dma_buf_get_n_planes(buffer) };
    let mut planes = Vec::with_capacity(n_planes as usize);
    for plane in 0..n_planes {
        let source_fd = unsafe { sys::wpe_buffer_dma_buf_get_fd(buffer, plane) };
        if source_fd < 0 {
            return None;
        }
        let fd = unsafe { libc::dup(source_fd) };
        if fd < 0 {
            return None;
        }
        let offset = unsafe { sys::wpe_buffer_dma_buf_get_offset(buffer, plane) };
        let stride = unsafe { sys::wpe_buffer_dma_buf_get_stride(buffer, plane) };
        planes.push(DmaBufPlane { fd, offset, stride });
    }
    Some(DmaBufFrame { format, modifier, planes })
}

pub struct View {
    web_view: *mut sys::WebKitWebView,
    view: *mut sys::WPEView,
    handler_id: sys::gulong,
    state: Box<RenderedState>,
}

impl View {
    pub fn new(display: &Display) -> Result<Self, Error> {
        let web_view = unsafe {
            sys::g_object_new(
                sys::webkit_web_view_get_type(),
                PROPERTY_DISPLAY.as_ptr() as *const c_char,
                display.raw as sys::gpointer,
                ptr::null::<c_char>(),
            ) as *mut sys::WebKitWebView
        };
        if web_view.is_null() {
            return Err(Error::NullPointer("g_object_new(WebKitWebView)"));
        }
        let view = unsafe { sys::webkit_web_view_get_wpe_view(web_view) };
        if view.is_null() {
            unsafe { sys::g_object_unref(web_view as sys::gpointer) };
            return Err(Error::NullPointer("webkit_web_view_get_wpe_view"));
        }
        let state = Box::new(RenderedState { frame: RefCell::new(None) });
        let user_data = (&*state) as *const RenderedState as sys::gpointer;
        let callback: unsafe extern "C" fn(*mut sys::WPEView, *mut sys::WPEBuffer, sys::gpointer) =
            on_buffer_rendered;
        let handler_id = unsafe {
            sys::g_signal_connect_data(
                view as sys::gpointer,
                SIGNAL_BUFFER_RENDERED.as_ptr() as *const c_char,
                Some(std::mem::transmute::<
                    unsafe extern "C" fn(*mut sys::WPEView, *mut sys::WPEBuffer, sys::gpointer),
                    unsafe extern "C" fn(),
                >(callback)),
                user_data,
                None,
                sys::G_CONNECT_DEFAULT,
            )
        };
        if handler_id == 0 {
            unsafe { sys::g_object_unref(web_view as sys::gpointer) };
            return Err(Error::NullPointer("g_signal_connect_data"));
        }
        Ok(Self { web_view, view, handler_id, state })
    }

    pub fn resize(&self, width: i32, height: i32) -> Result<(), Error> {
        let toplevel = unsafe { sys::wpe_view_get_toplevel(self.view) };
        if toplevel.is_null() {
            return Err(Error::NullPointer("wpe_view_get_toplevel"));
        }
        let accepted = unsafe { sys::wpe_toplevel_resize(toplevel, width, height) };
        if accepted == sys::FALSE {
            return Err(Error::Rejected("wpe_toplevel_resize"));
        }
        Ok(())
    }

    pub fn load_uri(&self, uri: &str) -> Result<(), Error> {
        let uri = CString::new(uri).map_err(|_| Error::InvalidArgument("uri"))?;
        unsafe { sys::webkit_web_view_load_uri(self.web_view, uri.as_ptr()) };
        Ok(())
    }

    pub fn load_html(&self, html: &str, base_uri: Option<&str>) -> Result<(), Error> {
        let html = CString::new(html).map_err(|_| Error::InvalidArgument("html"))?;
        let base = base_uri
            .map(CString::new)
            .transpose()
            .map_err(|_| Error::InvalidArgument("base_uri"))?;
        let base_ptr = base.as_ref().map_or(ptr::null(), |value| value.as_ptr());
        unsafe { sys::webkit_web_view_load_html(self.web_view, html.as_ptr(), base_ptr) };
        Ok(())
    }

    pub fn pointer_move(&self, x: f64, y: f64, delta_x: f64, delta_y: f64, time_ms: u32) {
        let event = unsafe {
            sys::wpe_event_pointer_move_new(
                sys::WPEEventType::PointerMove,
                self.view,
                sys::WPEInputSource::Mouse,
                time_ms,
                sys::WPE_MODIFIER_NONE,
                x,
                y,
                delta_x,
                delta_y,
            )
        };
        self.dispatch(event);
    }

    pub fn pointer_button(
        &self,
        button: u32,
        pressed: bool,
        x: f64,
        y: f64,
        press_count: u32,
        time_ms: u32,
    ) {
        let event_type =
            if pressed { sys::WPEEventType::PointerDown } else { sys::WPEEventType::PointerUp };
        let event = unsafe {
            sys::wpe_event_pointer_button_new(
                event_type,
                self.view,
                sys::WPEInputSource::Mouse,
                time_ms,
                sys::WPE_MODIFIER_NONE,
                button,
                x,
                y,
                press_count,
            )
        };
        self.dispatch(event);
    }

    pub fn scroll(&self, delta_x: f64, delta_y: f64, x: f64, y: f64, time_ms: u32) {
        let event = unsafe {
            sys::wpe_event_scroll_new(
                self.view,
                sys::WPEInputSource::Mouse,
                time_ms,
                sys::WPE_MODIFIER_NONE,
                delta_x,
                delta_y,
                sys::TRUE,
                sys::FALSE,
                x,
                y,
            )
        };
        self.dispatch(event);
    }

    pub fn key(&self, keycode: u32, keyval: u32, pressed: bool, time_ms: u32) {
        let event_type = if pressed {
            sys::WPEEventType::KeyboardKeyDown
        } else {
            sys::WPEEventType::KeyboardKeyUp
        };
        let event = unsafe {
            sys::wpe_event_keyboard_new(
                event_type,
                self.view,
                sys::WPEInputSource::Keyboard,
                time_ms,
                sys::WPE_MODIFIER_NONE,
                keycode,
                keyval,
            )
        };
        self.dispatch(event);
    }

    fn dispatch(&self, event: *mut sys::WPEEvent) {
        if event.is_null() {
            return;
        }
        unsafe {
            sys::wpe_view_event(self.view, event);
            sys::wpe_event_unref(event);
        }
    }

    pub fn pump_until_frame(&self, timeout: Duration) -> Result<Frame, Error> {
        let deadline = Instant::now() + timeout;
        let context = unsafe { sys::g_main_context_default() };
        loop {
            let ready = self.state.frame.try_borrow_mut().ok().and_then(|mut slot| slot.take());
            if let Some(frame) = ready {
                return Ok(frame);
            }
            unsafe { sys::g_main_context_iteration(context, sys::FALSE) };
            if Instant::now() >= deadline {
                return Err(Error::Timeout("buffer-rendered"));
            }
            std::thread::sleep(MAIN_LOOP_POLL_INTERVAL);
        }
    }
}

impl Drop for View {
    fn drop(&mut self) {
        unsafe {
            sys::g_signal_handler_disconnect(self.view as sys::gpointer, self.handler_id);
            sys::g_object_unref(self.web_view as sys::gpointer);
        }
    }
}
