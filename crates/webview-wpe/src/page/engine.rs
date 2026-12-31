use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::num::NonZeroU16;
use std::path::Path;
use std::ptr::{self, NonNull};
use std::slice;

use webview_wire::{
    BYTES_PER_PIXEL, FrameDescriptor, PageButton, PageCursor, PageModifiers, PagePoint, PageScript,
    PageScrollDelta, PageUnavailable, SlotId,
};

use crate::error::{Result, engine_error};
use crate::frames::FrameMemory;
use crate::policy::{self, DeadProxy};
use crate::sys;

const FILTER_NAME: &CStr = c"gitvane-page-network";
const DISPOSITION_HEADER: &CStr = c"Content-Disposition";
const WHITE: f64 = 1.0;

pub struct Object<T>(NonNull<T>);

impl<T> Object<T> {
    pub unsafe fn adopt(object: *mut T, what: &'static str) -> Result<Self> {
        NonNull::new(object).map(Self).ok_or(engine_error(what))
    }

    pub fn as_ptr(&self) -> *mut T {
        self.0.as_ptr()
    }
}

impl<T> Drop for Object<T> {
    fn drop(&mut self) {
        unsafe { sys::g_object_unref(self.0.as_ptr().cast()) };
    }
}

pub struct MainLoop(NonNull<sys::GMainLoop>);

impl MainLoop {
    pub fn new() -> Result<Self> {
        NonNull::new(unsafe { sys::g_main_loop_new(ptr::null_mut(), sys::FALSE) })
            .map(Self)
            .ok_or(engine_error("no main loop"))
    }

    pub fn run(&self) {
        unsafe { sys::g_main_loop_run(self.0.as_ptr()) };
    }

    pub fn quit(&self) {
        unsafe { sys::g_main_loop_quit(self.0.as_ptr()) };
    }
}

impl Drop for MainLoop {
    fn drop(&mut self) {
        unsafe { sys::g_main_loop_unref(self.0.as_ptr()) };
    }
}

pub fn c_string(text: impl Into<Vec<u8>>) -> Result<CString> {
    CString::new(text).map_err(|_| engine_error("a text contains a zero byte"))
}

pub unsafe fn text<'a>(text: *const c_char) -> Option<&'a str> {
    if text.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(text) }.to_str().ok()
}

fn required(holds: bool) -> Result<()> {
    if holds { Ok(()) } else { Err(PageUnavailable::Policy.into()) }
}

pub fn private_session(
    port: NonZeroU16,
    proxy: &DeadProxy,
) -> Result<Object<sys::WebKitNetworkSession>> {
    let proxy = c_string(proxy.uri())?;
    let direct = c_string(policy::direct_host(port))?;
    let direct_hosts = [direct.as_ptr(), ptr::null()];
    unsafe {
        let session =
            Object::adopt(sys::webkit_network_session_new_ephemeral(), "no network session")?;
        required(sys::webkit_network_session_is_ephemeral(session.as_ptr()) != sys::FALSE)?;
        let settings =
            sys::webkit_network_proxy_settings_new(proxy.as_ptr(), direct_hosts.as_ptr());
        required(!settings.is_null())?;
        sys::webkit_network_session_set_proxy_settings(
            session.as_ptr(),
            sys::WEBKIT_NETWORK_PROXY_MODE_CUSTOM,
            settings,
        );
        sys::webkit_network_proxy_settings_free(settings);
        Ok(session)
    }
}

pub fn restricted_settings() -> Result<Object<sys::WebKitSettings>> {
    unsafe {
        let owner = Object::adopt(sys::webkit_settings_new(), "no settings")?;
        let settings = owner.as_ptr();
        sys::webkit_settings_set_enable_webrtc(settings, sys::FALSE);
        sys::webkit_settings_set_enable_media_stream(settings, sys::FALSE);
        sys::webkit_settings_set_javascript_can_open_windows_automatically(settings, sys::FALSE);
        required(sys::webkit_settings_get_enable_webrtc(settings) == sys::FALSE)?;
        required(sys::webkit_settings_get_enable_media_stream(settings) == sys::FALSE)?;
        required(
            sys::webkit_settings_get_javascript_can_open_windows_automatically(settings)
                == sys::FALSE,
        )?;
        let features = sys::webkit_settings_get_all_features();
        required(!features.is_null())?;
        let refused = policy::REFUSED_FEATURES
            .iter()
            .try_for_each(|name| refuse_feature(settings, features, name));
        sys::webkit_feature_list_unref(features);
        refused?;
        Ok(owner)
    }
}

unsafe fn refuse_feature(
    settings: *mut sys::WebKitSettings,
    features: *mut sys::WebKitFeatureList,
    name: &str,
) -> Result<()> {
    unsafe {
        let feature = (0..sys::webkit_feature_list_get_length(features))
            .map(|index| sys::webkit_feature_list_get(features, index))
            .find(|feature| text(sys::webkit_feature_get_identifier(*feature)) == Some(name))
            .ok_or(PageUnavailable::Policy)?;
        sys::webkit_settings_set_feature_enabled(settings, feature, sys::FALSE);
        required(sys::webkit_settings_get_feature_enabled(settings, feature) == sys::FALSE)
    }
}

pub fn open_view(
    display: &Object<sys::WPEDisplay>,
    session: &Object<sys::WebKitNetworkSession>,
    settings: &Object<sys::WebKitSettings>,
    manager: &Object<sys::WebKitUserContentManager>,
) -> Result<Object<sys::WebKitWebView>> {
    let mut white = sys::WebKitColor { red: WHITE, green: WHITE, blue: WHITE, alpha: WHITE };
    unsafe {
        let web_view: *mut sys::WebKitWebView = sys::g_object_new(
            sys::webkit_web_view_get_type(),
            c"display".as_ptr(),
            display.as_ptr(),
            c"network-session".as_ptr(),
            session.as_ptr(),
            c"settings".as_ptr(),
            settings.as_ptr(),
            c"user-content-manager".as_ptr(),
            manager.as_ptr(),
            ptr::null::<c_char>(),
        )
        .cast();
        let web_view = Object::adopt(web_view, "no web view")?;
        sys::webkit_web_view_set_background_color(web_view.as_ptr(), &raw mut white);
        Ok(web_view)
    }
}

pub unsafe fn connect(
    instance: *mut c_void,
    signal: &CStr,
    handler: *const (),
    data: *mut c_void,
) -> Result<()> {
    let connected = unsafe {
        let handler = std::mem::transmute::<*const (), sys::GCallback>(handler);
        sys::g_signal_connect_data(
            instance,
            signal.as_ptr(),
            Some(handler),
            data,
            None,
            sys::G_CONNECT_DEFAULT,
        )
    };
    if connected == 0 { Err(engine_error("a signal is missing")) } else { Ok(()) }
}

pub unsafe fn compile_filter(
    port: NonZeroU16,
    directory: &Path,
    finished: sys::GAsyncReadyCallback,
    data: *mut c_void,
) -> Result<()> {
    let directory = c_string(directory.as_os_str().as_encoded_bytes())?;
    let rules = policy::network_rules(port);
    unsafe {
        let store = Object::adopt(
            sys::webkit_user_content_filter_store_new(directory.as_ptr()),
            "no filter store",
        )?;
        let source = sys::g_bytes_new(rules.as_ptr().cast(), rules.len());
        sys::webkit_user_content_filter_store_save(
            store.as_ptr(),
            FILTER_NAME.as_ptr(),
            source,
            ptr::null_mut(),
            Some(finished),
            data,
        );
        sys::g_bytes_unref(source);
    }
    Ok(())
}

pub unsafe fn install_filter(
    store: *mut c_void,
    result: *mut sys::GAsyncResult,
    web_view: *mut sys::WebKitWebView,
) -> Result<()> {
    let mut error = ptr::null_mut();
    unsafe {
        let filter =
            sys::webkit_user_content_filter_store_save_finish(store.cast(), result, &raw mut error);
        if !error.is_null() {
            sys::g_error_free(error);
        }
        required(!filter.is_null())?;
        let manager = sys::webkit_web_view_get_user_content_manager(web_view);
        if !manager.is_null() {
            sys::webkit_user_content_manager_add_filter(manager, filter);
        }
        sys::webkit_user_content_filter_unref(filter);
        required(!manager.is_null())
    }
}

pub unsafe fn navigation_url<'a>(decision: *mut sys::WebKitPolicyDecision) -> Option<&'a str> {
    unsafe {
        let action = sys::webkit_navigation_policy_decision_get_navigation_action(decision);
        if action.is_null() {
            return None;
        }
        let request = sys::webkit_navigation_action_get_request(action);
        if request.is_null() {
            return None;
        }
        let is_history = sys::webkit_navigation_action_get_navigation_type(action)
            == sys::WEBKIT_NAVIGATION_TYPE_BACK_FORWARD;
        text(sys::webkit_uri_request_get_uri(request))
            .filter(|url| !is_history || *url != policy::EMPTY_PAGE)
    }
}

pub unsafe fn shown_response_url<'a>(decision: *mut sys::WebKitPolicyDecision) -> Option<&'a str> {
    unsafe {
        let response = sys::webkit_response_policy_decision_get_response(decision);
        if response.is_null()
            || sys::webkit_response_policy_decision_is_mime_type_supported(decision) == sys::FALSE
        {
            return None;
        }
        let headers = sys::webkit_uri_response_get_http_headers(response);
        if !headers.is_null() {
            let disposition =
                sys::soup_message_headers_get_list(headers, DISPOSITION_HEADER.as_ptr());
            let readable = text(disposition);
            if disposition.is_null() != readable.is_none() || !policy::is_shown_in_page(readable) {
                return None;
            }
        }
        text(sys::webkit_uri_response_get_uri(response))
    }
}

pub unsafe fn was_superseded(error: *const sys::GError) -> bool {
    if error.is_null() {
        return false;
    }
    unsafe {
        let (domain, code) = ((*error).domain, (*error).code);
        (domain == sys::webkit_network_error_quark() && code == sys::WEBKIT_NETWORK_ERROR_CANCELLED)
            || (domain == sys::webkit_policy_error_quark()
                && code == sys::WEBKIT_POLICY_ERROR_FRAME_LOAD_INTERRUPTED_BY_POLICY_CHANGE)
    }
}

pub unsafe fn resize(
    view: *mut sys::WPEView,
    width: c_int,
    height: c_int,
    scale: f64,
) -> Result<()> {
    let (mut actual_width, mut actual_height) = (0, 0);
    unsafe {
        let toplevel = sys::wpe_view_get_toplevel(view);
        if toplevel.is_null() {
            return Err(engine_error("the view has no window"));
        }
        sys::wpe_toplevel_scale_changed(toplevel, scale);
        sys::wpe_toplevel_resize(toplevel, width, height);
        sys::wpe_toplevel_get_size(toplevel, &raw mut actual_width, &raw mut actual_height);
    }
    if (actual_width, actual_height) == (width, height) {
        Ok(())
    } else {
        Err(engine_error("the view kept another size"))
    }
}

pub unsafe fn copy_frame(
    buffer: *mut sys::WPEBuffer,
    slot: SlotId,
    memory: &FrameMemory,
) -> Result<FrameDescriptor> {
    let length = |value: c_int| {
        u32::try_from(value).map_err(|_| engine_error("a frame has a negative length"))
    };
    unsafe {
        let width = length(sys::wpe_buffer_get_width(buffer))?;
        let height = length(sys::wpe_buffer_get_height(buffer))?;
        let pixels = imported_pixels(buffer)?;
        let is_shared =
            sys::g_type_check_instance_is_a(buffer.cast(), sys::wpe_buffer_shm_get_type());
        let stride = if is_shared == sys::FALSE {
            usize::try_from(height).ok().and_then(|rows| pixels.len().checked_div(rows))
        } else {
            usize::try_from(sys::wpe_buffer_shm_get_stride(buffer)).ok()
        };
        let stride = stride
            .and_then(|stride| u32::try_from(stride).ok())
            .filter(|stride| stride.is_multiple_of(BYTES_PER_PIXEL))
            .ok_or(engine_error("a frame has no usable row length"))?;
        let frame = FrameDescriptor::checked(slot, width, height, stride)?;
        let pixels = usize::try_from(frame.byte_len())
            .ok()
            .and_then(|length| pixels.get(..length))
            .ok_or(engine_error("a frame is shorter than its size"))?;
        memory.write(slot, pixels)?;
        Ok(frame)
    }
}

pub fn monotonic_event_time() -> c_uint {
    let microseconds = unsafe { sys::g_get_monotonic_time() };
    (microseconds / 1000) as c_uint
}

pub fn wpe_modifiers(modifiers: PageModifiers) -> c_uint {
    let mut bits = 0;
    if modifiers.control {
        bits |= sys::WPE_MODIFIER_KEYBOARD_CONTROL;
    }
    if modifiers.shift {
        bits |= sys::WPE_MODIFIER_KEYBOARD_SHIFT;
    }
    if modifiers.alt {
        bits |= sys::WPE_MODIFIER_KEYBOARD_ALT;
    }
    if modifiers.meta {
        bits |= sys::WPE_MODIFIER_KEYBOARD_META;
    }
    bits
}

pub fn wpe_button(button: PageButton) -> c_uint {
    match button {
        PageButton::Left => sys::WPE_BUTTON_PRIMARY,
        PageButton::Middle => sys::WPE_BUTTON_MIDDLE,
        PageButton::Right => sys::WPE_BUTTON_SECONDARY,
    }
}

unsafe fn dispatch(view: *mut sys::WPEView, event: *mut sys::WPEEvent) -> Result<()> {
    unsafe {
        required(!event.is_null())?;
        sys::wpe_view_event(view, event);
        sys::wpe_event_unref(event);
    }
    Ok(())
}

pub unsafe fn pointer_motion(
    view: *mut sys::WPEView,
    kind: c_uint,
    time: c_uint,
    modifiers: c_uint,
    at: PagePoint,
) -> Result<()> {
    unsafe {
        let source = sys::WPE_INPUT_SOURCE_MOUSE;
        let event = sys::wpe_event_pointer_move_new(
            kind,
            view,
            source,
            time,
            modifiers,
            at.x(),
            at.y(),
            0.0,
            0.0,
        );
        dispatch(view, event)
    }
}

pub unsafe fn pointer_button(
    view: *mut sys::WPEView,
    down: bool,
    time: c_uint,
    modifiers: c_uint,
    button: c_uint,
    at: PagePoint,
    presses: c_uint,
) -> Result<()> {
    let kind = if down { sys::WPE_EVENT_POINTER_DOWN } else { sys::WPE_EVENT_POINTER_UP };
    unsafe {
        let source = sys::WPE_INPUT_SOURCE_MOUSE;
        let event = sys::wpe_event_pointer_button_new(
            kind,
            view,
            source,
            time,
            modifiers,
            button,
            at.x(),
            at.y(),
            presses,
        );
        dispatch(view, event)
    }
}

pub unsafe fn scroll(
    view: *mut sys::WPEView,
    time: c_uint,
    modifiers: c_uint,
    delta: PageScrollDelta,
    at: PagePoint,
) -> Result<()> {
    unsafe {
        let source = sys::WPE_INPUT_SOURCE_MOUSE;
        let precise = if delta.is_precise() { sys::TRUE } else { sys::FALSE };
        let event = sys::wpe_event_scroll_new(
            view,
            source,
            time,
            modifiers,
            delta.x(),
            delta.y(),
            precise,
            sys::FALSE,
            at.x(),
            at.y(),
        );
        dispatch(view, event)
    }
}

pub unsafe fn key(
    view: *mut sys::WPEView,
    kind: c_uint,
    time: c_uint,
    modifiers: c_uint,
    keyval: c_uint,
) -> Result<()> {
    unsafe {
        let source = sys::WPE_INPUT_SOURCE_KEYBOARD;
        let event = sys::wpe_event_keyboard_new(kind, view, source, time, modifiers, 0, keyval);
        dispatch(view, event)
    }
}

pub unsafe fn install_script(
    manager: *mut sys::WebKitUserContentManager,
    script: &PageScript,
) -> Result<()> {
    let source = c_string(script.source.as_str())?;
    let channel = c_string(script.channel.as_str())?;
    unsafe {
        let user_script = sys::webkit_user_script_new(
            source.as_ptr(),
            sys::WEBKIT_USER_CONTENT_INJECT_TOP_FRAME,
            sys::WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_START,
            ptr::null(),
            ptr::null(),
        );
        required(!user_script.is_null())?;
        sys::webkit_user_content_manager_add_script(manager, user_script);
        sys::webkit_user_script_unref(user_script);
        let registered = sys::webkit_user_content_manager_register_script_message_handler(
            manager,
            channel.as_ptr(),
            ptr::null(),
        );
        required(registered != sys::FALSE)
    }
}

pub unsafe fn run_script(web_view: *mut sys::WebKitWebView, source: &str) -> Result<()> {
    let source = c_string(source)?;
    unsafe {
        sys::webkit_web_view_evaluate_javascript(
            web_view,
            source.as_ptr(),
            -1,
            ptr::null(),
            ptr::null(),
            ptr::null_mut(),
            None,
            ptr::null_mut(),
        );
    }
    Ok(())
}

pub unsafe fn script_message_text(value: *mut sys::JSCValue) -> Option<String> {
    unsafe {
        if sys::jsc_value_is_string(value) == sys::FALSE {
            return None;
        }
        let raw = sys::jsc_value_to_string(value);
        if raw.is_null() {
            return None;
        }
        let owned = text(raw.cast_const()).map(str::to_owned);
        sys::g_free(raw.cast());
        owned
    }
}

pub unsafe fn page_cursor(hit_test_result: *mut sys::WebKitHitTestResult) -> PageCursor {
    unsafe {
        if sys::webkit_hit_test_result_context_is_link(hit_test_result) != sys::FALSE {
            PageCursor::Pointer
        } else if sys::webkit_hit_test_result_context_is_editable(hit_test_result) != sys::FALSE {
            PageCursor::Text
        } else {
            PageCursor::Default
        }
    }
}

unsafe fn imported_pixels<'a>(buffer: *mut sys::WPEBuffer) -> Result<&'a [u8]> {
    let mut error = ptr::null_mut();
    let mut size = 0;
    unsafe {
        let bytes = sys::wpe_buffer_import_to_pixels(buffer, &raw mut error);
        if !error.is_null() {
            sys::g_error_free(error);
            return Err(engine_error("a frame cannot be read"));
        }
        if bytes.is_null() {
            return Err(engine_error("a frame has no pixels"));
        }
        let data = sys::g_bytes_get_data(bytes, &raw mut size);
        if data.is_null() || isize::try_from(size).is_err() {
            return Err(engine_error("a frame has no pixels"));
        }
        Ok(slice::from_raw_parts(data.cast(), size))
    }
}
