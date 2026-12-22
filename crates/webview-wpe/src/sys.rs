// Hand-transcribed from the wpewebkit-2.52.6 headers, see NGG-4180.

use std::os::raw::{c_char, c_int, c_ulong, c_void};

pub type GBoolean = c_int;
pub type GInt = c_int;
pub type GUint = u32;
pub type GUint32 = u32;
pub type GUint64 = u64;
pub type GDouble = f64;
pub type GSize = usize;
pub type GUlong = c_ulong;
pub type GQuark = GUint32;
pub type GType = GSize;
pub type GPointer = *mut c_void;
pub type GConstPointer = *const c_void;

pub const G_CONNECT_DEFAULT: c_int = 0;
pub const TRUE: GBoolean = 1;
pub const FALSE: GBoolean = 0;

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
    pub code: GInt,
    pub message: *mut c_char,
}

// Source/WebKit/WPEPlatform/wpe/WPEEvent.h: declared in declaration order,
// matching the plain C enum's default sequential discriminants.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WPEEventType {
    PointerDown = 1,
    PointerUp = 2,
    PointerMove = 3,
    KeyboardKeyDown = 7,
    KeyboardKeyUp = 8,
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum WPEInputSource {
    Mouse = 0,
    Keyboard = 2,
}

pub type WPEModifiers = GUint32;
pub const WPE_MODIFIER_NONE: WPEModifiers = 0;

pub type GCallback = Option<unsafe extern "C" fn()>;
pub type GClosureNotify = Option<unsafe extern "C" fn(data: GPointer, closure: *mut GClosure)>;

unsafe extern "C" {
    // glib-2.0 / gobject-2.0
    pub fn g_object_unref(object: GPointer);
    pub fn g_object_new(object_type: GType, first_property_name: *const c_char, ...) -> GPointer;
    pub fn g_signal_connect_data(
        instance: GPointer,
        detailed_signal: *const c_char,
        c_handler: GCallback,
        data: GPointer,
        destroy_data: GClosureNotify,
        connect_flags: c_int,
    ) -> GUlong;
    pub fn g_signal_handler_disconnect(instance: GPointer, handler_id: GUlong);
    pub fn g_main_context_default() -> *mut GMainContext;
    pub fn g_main_context_iteration(context: *mut GMainContext, may_block: GBoolean) -> GBoolean;
    pub fn g_bytes_get_data(bytes: *mut GBytes, size: *mut GSize) -> GConstPointer;
    pub fn g_error_free(error: *mut GError);
    pub fn g_type_check_instance_is_a(instance: GPointer, iface_type: GType) -> GBoolean;

    // wpe-platform-headless-2.0: Source/WebKit/WPEPlatform/wpe/headless/WPEDisplayHeadless.h
    pub fn wpe_display_headless_new() -> *mut WPEDisplay;

    // wpe-platform-2.0: Source/WebKit/WPEPlatform/wpe/WPEView.h
    pub fn wpe_view_get_toplevel(view: *mut WPEView) -> *mut WPEToplevel;
    pub fn wpe_view_event(view: *mut WPEView, event: *mut WPEEvent);

    // wpe-platform-2.0: Source/WebKit/WPEPlatform/wpe/WPEToplevel.h
    pub fn wpe_toplevel_resize(toplevel: *mut WPEToplevel, width: c_int, height: c_int)
    -> GBoolean;

    // wpe-platform-2.0: Source/WebKit/WPEPlatform/wpe/WPEEvent.h
    pub fn wpe_event_unref(event: *mut WPEEvent);
    pub fn wpe_event_pointer_move_new(
        event_type: WPEEventType,
        view: *mut WPEView,
        source: WPEInputSource,
        time: GUint32,
        modifiers: WPEModifiers,
        x: GDouble,
        y: GDouble,
        delta_x: GDouble,
        delta_y: GDouble,
    ) -> *mut WPEEvent;
    pub fn wpe_event_pointer_button_new(
        event_type: WPEEventType,
        view: *mut WPEView,
        source: WPEInputSource,
        time: GUint32,
        modifiers: WPEModifiers,
        button: GUint,
        x: GDouble,
        y: GDouble,
        press_count: GUint,
    ) -> *mut WPEEvent;
    pub fn wpe_event_scroll_new(
        view: *mut WPEView,
        source: WPEInputSource,
        time: GUint32,
        modifiers: WPEModifiers,
        delta_x: GDouble,
        delta_y: GDouble,
        precise_deltas: GBoolean,
        is_stop: GBoolean,
        x: GDouble,
        y: GDouble,
    ) -> *mut WPEEvent;
    pub fn wpe_event_keyboard_new(
        event_type: WPEEventType,
        view: *mut WPEView,
        source: WPEInputSource,
        time: GUint32,
        modifiers: WPEModifiers,
        keycode: GUint,
        keyval: GUint,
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
    pub fn wpe_buffer_dma_buf_get_format(buffer: *mut WPEBuffer) -> GUint32;
    pub fn wpe_buffer_dma_buf_get_n_planes(buffer: *mut WPEBuffer) -> GUint32;
    pub fn wpe_buffer_dma_buf_get_fd(buffer: *mut WPEBuffer, plane: GUint32) -> c_int;
    pub fn wpe_buffer_dma_buf_get_offset(buffer: *mut WPEBuffer, plane: GUint32) -> GUint32;
    pub fn wpe_buffer_dma_buf_get_stride(buffer: *mut WPEBuffer, plane: GUint32) -> GUint32;
    pub fn wpe_buffer_dma_buf_get_modifier(buffer: *mut WPEBuffer) -> GUint64;

    // wpe-platform-2.0: Source/WebKit/WPEPlatform/wpe/WPEBufferSHM.h
    pub fn wpe_buffer_shm_get_type() -> GType;
    pub fn wpe_buffer_shm_get_stride(buffer: *mut WPEBuffer) -> GUint;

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
