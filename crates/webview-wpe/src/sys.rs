#![allow(non_camel_case_types, non_snake_case)]
// NGG-4180: hand-transcribed from the wpewebkit-2.52.6 source headers
// (Source/WebKit/WPEPlatform/wpe/*.h, Source/WebKit/UIProcess/API/glib/
// WebKitWebView.h.in) that nix/wpewebkit.nix builds, not bindgen output.
// GObject-derived types are opaque; every access goes through the
// functions declared below, so no internal struct layout is assumed.

use std::os::raw::{c_char, c_int, c_void};

pub type gboolean = c_int;
pub type gint = c_int;
pub type guint = u32;
pub type guint32 = u32;
pub type guint64 = u64;
pub type gint64 = i64;
pub type gdouble = f64;
pub type gsize = usize;
pub type gulong = u64;
pub type GQuark = guint32;
pub type GType = gsize;
pub type gpointer = *mut c_void;
pub type gconstpointer = *const c_void;

pub const G_CONNECT_DEFAULT: c_int = 0;
pub const TRUE: gboolean = 1;
pub const FALSE: gboolean = 0;

#[repr(C)]
pub struct WPEDisplay {
    _private: [u8; 0],
}
#[repr(C)]
pub struct WPEView {
    _private: [u8; 0],
}
#[repr(C)]
pub struct WPEToplevel {
    _private: [u8; 0],
}
#[repr(C)]
pub struct WPEBuffer {
    _private: [u8; 0],
}
#[repr(C)]
pub struct WPEEvent {
    _private: [u8; 0],
}
#[repr(C)]
pub struct WebKitWebView {
    _private: [u8; 0],
}
#[repr(C)]
pub struct GMainContext {
    _private: [u8; 0],
}
#[repr(C)]
pub struct GBytes {
    _private: [u8; 0],
}
#[repr(C)]
pub struct GClosure {
    _private: [u8; 0],
}

// Source/WebKit/WPEPlatform/wpe/WPEError.h and glib's gerror.h: GError is
// a public, ABI-stable struct (domain, code, message), not opaque.
#[repr(C)]
pub struct GError {
    pub domain: GQuark,
    pub code: gint,
    pub message: *mut c_char,
}

// Source/WebKit/WPEPlatform/wpe/WPEEvent.h: declared in declaration order,
// matching the plain C enum's default sequential discriminants.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WPEEventType {
    None = 0,
    PointerDown = 1,
    PointerUp = 2,
    PointerMove = 3,
    PointerEnter = 4,
    PointerLeave = 5,
    Scroll = 6,
    KeyboardKeyDown = 7,
    KeyboardKeyUp = 8,
    TouchDown = 9,
    TouchUp = 10,
    TouchMove = 11,
    TouchCancel = 12,
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WPEInputSource {
    Mouse = 0,
    Pen = 1,
    Keyboard = 2,
    Touchscreen = 3,
    Touchpad = 4,
    Trackpoint = 5,
    TabletPad = 6,
}

pub type WPEModifiers = guint32;
pub const WPE_MODIFIER_NONE: WPEModifiers = 0;

pub type GCallback = Option<unsafe extern "C" fn()>;
pub type GClosureNotify = Option<unsafe extern "C" fn(data: gpointer, closure: *mut GClosure)>;

unsafe extern "C" {
    // glib-2.0 / gobject-2.0
    pub fn g_object_ref(object: gpointer) -> gpointer;
    pub fn g_object_unref(object: gpointer);
    pub fn g_object_new(object_type: GType, first_property_name: *const c_char, ...) -> gpointer;
    pub fn g_signal_connect_data(
        instance: gpointer,
        detailed_signal: *const c_char,
        c_handler: GCallback,
        data: gpointer,
        destroy_data: GClosureNotify,
        connect_flags: c_int,
    ) -> gulong;
    pub fn g_signal_handler_disconnect(instance: gpointer, handler_id: gulong);
    pub fn g_main_context_default() -> *mut GMainContext;
    pub fn g_main_context_iteration(context: *mut GMainContext, may_block: gboolean) -> gboolean;
    pub fn g_bytes_get_data(bytes: *mut GBytes, size: *mut gsize) -> gconstpointer;
    pub fn g_error_free(error: *mut GError);
    pub fn g_type_check_instance_is_a(instance: gpointer, iface_type: GType) -> gboolean;

    // wpe-platform-headless-2.0: Source/WebKit/WPEPlatform/wpe/headless/WPEDisplayHeadless.h
    pub fn wpe_display_headless_new() -> *mut WPEDisplay;

    // wpe-platform-2.0: Source/WebKit/WPEPlatform/wpe/WPEView.h
    pub fn wpe_view_get_toplevel(view: *mut WPEView) -> *mut WPEToplevel;
    pub fn wpe_view_get_width(view: *mut WPEView) -> c_int;
    pub fn wpe_view_get_height(view: *mut WPEView) -> c_int;
    pub fn wpe_view_event(view: *mut WPEView, event: *mut WPEEvent);

    // wpe-platform-2.0: Source/WebKit/WPEPlatform/wpe/WPEToplevel.h
    pub fn wpe_toplevel_resize(toplevel: *mut WPEToplevel, width: c_int, height: c_int)
    -> gboolean;
    pub fn wpe_toplevel_get_size(toplevel: *mut WPEToplevel, width: *mut c_int, height: *mut c_int);

    // wpe-platform-2.0: Source/WebKit/WPEPlatform/wpe/WPEEvent.h
    pub fn wpe_event_unref(event: *mut WPEEvent);
    pub fn wpe_event_pointer_move_new(
        event_type: WPEEventType,
        view: *mut WPEView,
        source: WPEInputSource,
        time: guint32,
        modifiers: WPEModifiers,
        x: gdouble,
        y: gdouble,
        delta_x: gdouble,
        delta_y: gdouble,
    ) -> *mut WPEEvent;
    pub fn wpe_event_pointer_button_new(
        event_type: WPEEventType,
        view: *mut WPEView,
        source: WPEInputSource,
        time: guint32,
        modifiers: WPEModifiers,
        button: guint,
        x: gdouble,
        y: gdouble,
        press_count: guint,
    ) -> *mut WPEEvent;
    pub fn wpe_event_scroll_new(
        view: *mut WPEView,
        source: WPEInputSource,
        time: guint32,
        modifiers: WPEModifiers,
        delta_x: gdouble,
        delta_y: gdouble,
        precise_deltas: gboolean,
        is_stop: gboolean,
        x: gdouble,
        y: gdouble,
    ) -> *mut WPEEvent;
    pub fn wpe_event_keyboard_new(
        event_type: WPEEventType,
        view: *mut WPEView,
        source: WPEInputSource,
        time: guint32,
        modifiers: WPEModifiers,
        keycode: guint,
        keyval: guint,
    ) -> *mut WPEEvent;

    // wpe-platform-2.0: Source/WebKit/WPEPlatform/wpe/WPEBuffer.h
    pub fn wpe_buffer_get_width(buffer: *mut WPEBuffer) -> c_int;
    pub fn wpe_buffer_get_height(buffer: *mut WPEBuffer) -> c_int;
    pub fn wpe_buffer_import_to_pixels(
        buffer: *mut WPEBuffer,
        error: *mut *mut GError,
    ) -> *mut GBytes;

    // wpe-platform-2.0: Source/WebKit/WPEPlatform/wpe/WPEBufferDMABuf.h
    pub fn wpe_buffer_dma_buf_get_type() -> GType;
    pub fn wpe_buffer_dma_buf_get_format(buffer: *mut WPEBuffer) -> guint32;
    pub fn wpe_buffer_dma_buf_get_n_planes(buffer: *mut WPEBuffer) -> guint32;
    pub fn wpe_buffer_dma_buf_get_fd(buffer: *mut WPEBuffer, plane: guint32) -> c_int;
    pub fn wpe_buffer_dma_buf_get_offset(buffer: *mut WPEBuffer, plane: guint32) -> guint32;
    pub fn wpe_buffer_dma_buf_get_stride(buffer: *mut WPEBuffer, plane: guint32) -> guint32;
    pub fn wpe_buffer_dma_buf_get_modifier(buffer: *mut WPEBuffer) -> guint64;

    // wpe-webkit-2.0: Source/WebKit/UIProcess/API/glib/WebKitWebView.h.in
    pub fn webkit_web_view_get_type() -> GType;
    pub fn webkit_web_view_get_wpe_view(web_view: *mut WebKitWebView) -> *mut WPEView;
    pub fn webkit_web_view_load_uri(web_view: *mut WebKitWebView, uri: *const c_char);
    pub fn webkit_web_view_load_html(
        web_view: *mut WebKitWebView,
        content: *const c_char,
        base_uri: *const c_char,
    );
}
