// see NGG-4180
mod sys;

use std::cell::RefCell;
use std::ffi::{CStr, CString};
use std::fmt;
use std::marker::PhantomData;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::os::raw::c_char;
use std::ptr;
use std::sync::OnceLock;
use std::thread::{self, ThreadId};
use std::time::{Duration, Instant};

const PROPERTY_DISPLAY: &[u8] = b"display\0";
const SIGNAL_BUFFER_RENDERED: &[u8] = b"buffer-rendered\0";
const MAIN_LOOP_POLL_INTERVAL: Duration = Duration::from_millis(2);

static OWNING_THREAD: OnceLock<ThreadId> = OnceLock::new();

fn check_thread(what: &'static str) -> Result<(), Error> {
    let owner = *OWNING_THREAD.get_or_init(|| thread::current().id());
    if owner == thread::current().id() { Ok(()) } else { Err(Error::WrongThread(what)) }
}

#[derive(Debug)]
pub enum Error {
    NullPointer(&'static str),
    Rejected(&'static str),
    InvalidArgument(&'static str),
    Timeout(&'static str),
    WrongThread(&'static str),
    Os(&'static str, std::io::Error),
    Native(&'static str, Option<String>),
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NullPointer(what) => write!(formatter, "{what} returned null"),
            Error::Rejected(what) => write!(formatter, "{what} was rejected"),
            Error::InvalidArgument(what) => write!(formatter, "invalid argument: {what}"),
            Error::Timeout(what) => write!(formatter, "timed out waiting for {what}"),
            Error::WrongThread(what) => {
                write!(formatter, "{what} was called from a thread that does not own WebKit")
            }
            Error::Os(what, source) => write!(formatter, "{what} failed: {source}"),
            Error::Native(what, Some(message)) => write!(formatter, "{what} failed: {message}"),
            Error::Native(what, None) => write!(formatter, "{what} failed without a message"),
        }
    }
}

impl std::error::Error for Error {}

const BYTES_PER_PIXEL: usize = 4;

pub struct Display {
    raw: *mut sys::WPEDisplay,
}

impl Display {
    pub fn new_headless() -> Result<Self, Error> {
        check_thread("Display::new_headless")?;
        let raw = unsafe { sys::wpe_display_headless_new() };
        if raw.is_null() {
            return Err(Error::NullPointer("wpe_display_headless_new"));
        }
        Ok(Self { raw })
    }
}

impl Drop for Display {
    fn drop(&mut self) {
        unsafe { sys::g_object_unref(self.raw as sys::GPointer) };
    }
}

pub struct DmaBufPlane {
    pub fd: OwnedFd,
    pub offset: u32,
    pub stride: u32,
}

pub struct DmaBufFrame {
    pub format: u32,
    pub modifier: u64,
    pub planes: Vec<DmaBufPlane>,
}

pub struct Pixels {
    pub stride: usize,
    pub bytes: Vec<u8>,
}

pub struct Frame {
    pub width: i32,
    pub height: i32,
    pub pixels: Result<Pixels, Error>,
    pub dmabuf: Option<DmaBufFrame>,
}

struct RenderedState {
    outcome: RefCell<Option<Result<Frame, Error>>>,
}

unsafe extern "C" fn on_buffer_rendered(
    _view: *mut sys::WPEView,
    buffer: *mut sys::WPEBuffer,
    user_data: sys::GPointer,
) {
    if user_data.is_null() {
        return;
    }
    let state = unsafe { &*(user_data as *const RenderedState) };
    let outcome = if buffer.is_null() {
        Err(Error::NullPointer("buffer-rendered"))
    } else {
        unsafe { build_frame(buffer) }
    };
    let mut slot = state.outcome.borrow_mut();
    if !matches!(*slot, Some(Err(_))) {
        *slot = Some(outcome);
    }
}

unsafe fn build_frame(buffer: *mut sys::WPEBuffer) -> Result<Frame, Error> {
    let width = unsafe { sys::wpe_buffer_get_width(buffer) };
    let height = unsafe { sys::wpe_buffer_get_height(buffer) };
    let pixels = unsafe { import_pixels(buffer, width, height) };
    let dmabuf = unsafe { dma_buf_frame(buffer) }?;
    Ok(Frame { width, height, pixels, dmabuf })
}

unsafe fn gerror_message(error: *const sys::GError) -> Option<String> {
    let message = unsafe { (*error).message };
    if message.is_null() {
        return None;
    }
    Some(unsafe { CStr::from_ptr(message) }.to_string_lossy().into_owned())
}

unsafe fn buffer_stride(
    buffer: *mut sys::WPEBuffer,
    width: i32,
    height: i32,
    size: usize,
) -> Result<usize, Error> {
    let row = usize::try_from(width).map_err(|_| Error::InvalidArgument("wpe_buffer_get_width"))?
        * BYTES_PER_PIXEL;
    let rows =
        usize::try_from(height).map_err(|_| Error::InvalidArgument("wpe_buffer_get_height"))?;
    let is_shm = unsafe {
        sys::g_type_check_instance_is_a(buffer as sys::GPointer, sys::wpe_buffer_shm_get_type())
    };
    let stride = if is_shm == sys::FALSE {
        size.checked_div(rows).ok_or(Error::InvalidArgument("wpe_buffer_get_height"))?
    } else {
        unsafe { sys::wpe_buffer_shm_get_stride(buffer) as usize }
    };
    let packed = stride.checked_mul(rows).ok_or(Error::Rejected("wpe_buffer_import_to_pixels"))?;
    if row == 0 || stride < row || packed > size {
        return Err(Error::Rejected("wpe_buffer_import_to_pixels"));
    }
    Ok(stride)
}

unsafe fn import_pixels(
    buffer: *mut sys::WPEBuffer,
    width: i32,
    height: i32,
) -> Result<Pixels, Error> {
    let mut error: *mut sys::GError = ptr::null_mut();
    // The GBytes stays owned by `buffer` (transfer none, NGG-4180).
    let bytes = unsafe { sys::wpe_buffer_import_to_pixels(buffer, &mut error) };
    if !error.is_null() {
        let message = unsafe { gerror_message(error) };
        unsafe { sys::g_error_free(error) };
        return Err(Error::Native("wpe_buffer_import_to_pixels", message));
    }
    if bytes.is_null() {
        return Err(Error::NullPointer("wpe_buffer_import_to_pixels"));
    }
    let mut size: sys::GSize = 0;
    let data = unsafe { sys::g_bytes_get_data(bytes, &mut size) };
    if data.is_null() || size == 0 {
        return Err(Error::Rejected("g_bytes_get_data"));
    }
    if size > (isize::MAX as sys::GSize) {
        return Err(Error::Rejected("g_bytes_get_data"));
    }
    let bytes = unsafe { std::slice::from_raw_parts(data as *const u8, size) }.to_vec();
    let stride = unsafe { buffer_stride(buffer, width, height, bytes.len()) }?;
    Ok(Pixels { stride, bytes })
}

unsafe fn dma_buf_frame(buffer: *mut sys::WPEBuffer) -> Result<Option<DmaBufFrame>, Error> {
    let is_dma_buf = unsafe {
        sys::g_type_check_instance_is_a(buffer as sys::GPointer, sys::wpe_buffer_dma_buf_get_type())
    };
    if is_dma_buf == sys::FALSE {
        return Ok(None);
    }
    let format = unsafe { sys::wpe_buffer_dma_buf_get_format(buffer) };
    let modifier = unsafe { sys::wpe_buffer_dma_buf_get_modifier(buffer) };
    let n_planes = unsafe { sys::wpe_buffer_dma_buf_get_n_planes(buffer) };
    let mut planes = Vec::with_capacity(n_planes as usize);
    for plane in 0..n_planes {
        let source_fd = unsafe { sys::wpe_buffer_dma_buf_get_fd(buffer, plane) };
        if source_fd < 0 {
            return Err(Error::Rejected("wpe_buffer_dma_buf_get_fd"));
        }
        let fd = unsafe { BorrowedFd::borrow_raw(source_fd) }
            .try_clone_to_owned()
            .map_err(|source| Error::Os("dup", source))?;
        let offset = unsafe { sys::wpe_buffer_dma_buf_get_offset(buffer, plane) };
        let stride = unsafe { sys::wpe_buffer_dma_buf_get_stride(buffer, plane) };
        planes.push(DmaBufPlane { fd, offset, stride });
    }
    Ok(Some(DmaBufFrame { format, modifier, planes }))
}

pub struct View<'display> {
    web_view: *mut sys::WebKitWebView,
    view: *mut sys::WPEView,
    handler_id: sys::GUlong,
    state: Box<RenderedState>,
    display: PhantomData<&'display Display>,
}

impl<'display> View<'display> {
    pub fn new(display: &'display Display) -> Result<Self, Error> {
        check_thread("View::new")?;
        let web_view = unsafe {
            sys::g_object_new(
                sys::webkit_web_view_get_type(),
                PROPERTY_DISPLAY.as_ptr() as *const c_char,
                display.raw as sys::GPointer,
                ptr::null::<c_char>(),
            ) as *mut sys::WebKitWebView
        };
        if web_view.is_null() {
            return Err(Error::NullPointer("g_object_new(WebKitWebView)"));
        }
        let view = unsafe { sys::webkit_web_view_get_wpe_view(web_view) };
        if view.is_null() {
            unsafe { sys::g_object_unref(web_view as sys::GPointer) };
            return Err(Error::NullPointer("webkit_web_view_get_wpe_view"));
        }
        let state = Box::new(RenderedState { outcome: RefCell::new(None) });
        let user_data = (&*state) as *const RenderedState as sys::GPointer;
        let callback: unsafe extern "C" fn(*mut sys::WPEView, *mut sys::WPEBuffer, sys::GPointer) =
            on_buffer_rendered;
        let handler_id = unsafe {
            sys::g_signal_connect_data(
                view as sys::GPointer,
                SIGNAL_BUFFER_RENDERED.as_ptr() as *const c_char,
                Some(std::mem::transmute::<
                    unsafe extern "C" fn(*mut sys::WPEView, *mut sys::WPEBuffer, sys::GPointer),
                    unsafe extern "C" fn(),
                >(callback)),
                user_data,
                None,
                sys::G_CONNECT_DEFAULT,
            )
        };
        if handler_id == 0 {
            unsafe { sys::g_object_unref(web_view as sys::GPointer) };
            return Err(Error::NullPointer("g_signal_connect_data"));
        }
        Ok(Self { web_view, view, handler_id, state, display: PhantomData })
    }

    pub fn resize(&self, width: i32, height: i32) -> Result<(), Error> {
        check_thread("resize")?;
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
        check_thread("load_uri")?;
        let uri = CString::new(uri).map_err(|_| Error::InvalidArgument("uri"))?;
        self.state.outcome.borrow_mut().take();
        unsafe { sys::webkit_web_view_load_uri(self.web_view, uri.as_ptr()) };
        Ok(())
    }

    pub fn load_html(&self, html: &str, base_uri: Option<&str>) -> Result<(), Error> {
        check_thread("load_html")?;
        let html = CString::new(html).map_err(|_| Error::InvalidArgument("html"))?;
        let base = base_uri
            .map(CString::new)
            .transpose()
            .map_err(|_| Error::InvalidArgument("base_uri"))?;
        let base_ptr = base.as_ref().map_or(ptr::null(), |value| value.as_ptr());
        self.state.outcome.borrow_mut().take();
        unsafe { sys::webkit_web_view_load_html(self.web_view, html.as_ptr(), base_ptr) };
        Ok(())
    }

    pub fn pointer_move(
        &self,
        x: f64,
        y: f64,
        delta_x: f64,
        delta_y: f64,
        time_ms: u32,
    ) -> Result<(), Error> {
        check_thread("pointer_move")?;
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
        self.dispatch(event, "wpe_event_pointer_move_new")
    }

    pub fn pointer_button(
        &self,
        button: u32,
        pressed: bool,
        x: f64,
        y: f64,
        press_count: u32,
        time_ms: u32,
    ) -> Result<(), Error> {
        check_thread("pointer_button")?;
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
        self.dispatch(event, "wpe_event_pointer_button_new")
    }

    pub fn scroll(
        &self,
        delta_x: f64,
        delta_y: f64,
        x: f64,
        y: f64,
        time_ms: u32,
    ) -> Result<(), Error> {
        check_thread("scroll")?;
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
        self.dispatch(event, "wpe_event_scroll_new")
    }

    pub fn key(&self, keycode: u32, keyval: u32, pressed: bool, time_ms: u32) -> Result<(), Error> {
        check_thread("key")?;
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
        self.dispatch(event, "wpe_event_keyboard_new")
    }

    fn dispatch(&self, event: *mut sys::WPEEvent, what: &'static str) -> Result<(), Error> {
        if event.is_null() {
            return Err(Error::NullPointer(what));
        }
        unsafe {
            sys::wpe_view_event(self.view, event);
            sys::wpe_event_unref(event);
        }
        Ok(())
    }

    pub fn pump_until_frame(&self, timeout: Duration) -> Result<Frame, Error> {
        check_thread("pump_until_frame")?;
        let deadline = Instant::now() + timeout;
        let context = unsafe { sys::g_main_context_default() };
        loop {
            if let Some(outcome) = self.state.outcome.borrow_mut().take() {
                return outcome;
            }
            unsafe { sys::g_main_context_iteration(context, sys::FALSE) };
            if let Some(outcome) = self.state.outcome.borrow_mut().take() {
                return outcome;
            }
            if Instant::now() >= deadline {
                return Err(Error::Timeout("buffer-rendered"));
            }
            std::thread::sleep(MAIN_LOOP_POLL_INTERVAL);
        }
    }
}

impl Drop for View<'_> {
    fn drop(&mut self) {
        unsafe {
            sys::g_signal_handler_disconnect(self.view as sys::GPointer, self.handler_id);
            sys::g_object_unref(self.web_view as sys::GPointer);
        }
    }
}
