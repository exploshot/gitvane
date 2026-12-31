// Hand-transcribed from the wpewebkit-2.52.6 headers.

use std::ffi::{c_char, c_double, c_int, c_uint, c_ulong, c_void};

pub type GBoolean = c_int;
pub type GSize = usize;
pub type GType = GSize;
pub type GQuark = u32;
pub type GPointer = *mut c_void;
pub type GCallback = unsafe extern "C" fn();
pub type GClosureNotify = unsafe extern "C" fn(GPointer, *mut c_void);
pub type GAsyncReadyCallback = unsafe extern "C" fn(GPointer, *mut GAsyncResult, GPointer);
pub type GSourceFunc = unsafe extern "C" fn(GPointer) -> GBoolean;
pub type GUnixFDSourceFunc = unsafe extern "C" fn(c_int, c_uint, GPointer) -> GBoolean;

pub const TRUE: GBoolean = 1;
pub const FALSE: GBoolean = 0;
pub const G_CONNECT_DEFAULT: c_uint = 0;
pub const G_IO_IN: c_uint = 1;
pub const G_IO_ERR: c_uint = 8;
pub const G_IO_HUP: c_uint = 16;

pub const WPE_EVENT_POINTER_DOWN: c_uint = 1;
pub const WPE_EVENT_POINTER_UP: c_uint = 2;
pub const WPE_EVENT_POINTER_MOVE: c_uint = 3;
pub const WPE_EVENT_POINTER_ENTER: c_uint = 4;
pub const WPE_EVENT_POINTER_LEAVE: c_uint = 5;
pub const WPE_EVENT_KEYBOARD_KEY_DOWN: c_uint = 7;
pub const WPE_EVENT_KEYBOARD_KEY_UP: c_uint = 8;

pub const WPE_INPUT_SOURCE_MOUSE: c_uint = 0;
pub const WPE_INPUT_SOURCE_KEYBOARD: c_uint = 2;

pub const WPE_MODIFIER_KEYBOARD_CONTROL: c_uint = 1 << 0;
pub const WPE_MODIFIER_KEYBOARD_SHIFT: c_uint = 1 << 1;
pub const WPE_MODIFIER_KEYBOARD_ALT: c_uint = 1 << 2;
pub const WPE_MODIFIER_KEYBOARD_META: c_uint = 1 << 3;

pub const WPE_BUTTON_PRIMARY: c_uint = 1;
pub const WPE_BUTTON_MIDDLE: c_uint = 2;
pub const WPE_BUTTON_SECONDARY: c_uint = 3;

pub const WEBKIT_USER_CONTENT_INJECT_TOP_FRAME: c_uint = 1;
pub const WEBKIT_USER_SCRIPT_INJECT_AT_DOCUMENT_START: c_uint = 0;

pub const WEBKIT_NETWORK_PROXY_MODE_CUSTOM: c_uint = 2;
pub const WEBKIT_POLICY_DECISION_TYPE_NAVIGATION_ACTION: c_uint = 0;
pub const WEBKIT_POLICY_DECISION_TYPE_RESPONSE: c_uint = 2;
pub const WEBKIT_NAVIGATION_TYPE_BACK_FORWARD: c_uint = 2;
pub const WEBKIT_LOAD_STARTED: c_uint = 0;
pub const WEBKIT_LOAD_COMMITTED: c_uint = 2;
pub const WEBKIT_LOAD_FINISHED: c_uint = 3;
pub const WEBKIT_NETWORK_ERROR_CANCELLED: c_int = 302;
pub const WEBKIT_POLICY_ERROR_FRAME_LOAD_INTERRUPTED_BY_POLICY_CHANGE: c_int = 102;

macro_rules! opaque {
    ($($name:ident),+ $(,)?) => {
        $(#[repr(C)]
        pub struct $name {
            _private: [u8; 0],
        })+
    };
}

opaque!(
    GAsyncResult,
    GBytes,
    GMainContext,
    GMainLoop,
    JSCValue,
    SoupMessageHeaders,
    WPEBuffer,
    WPEDisplay,
    WPEEvent,
    WPEToplevel,
    WPEView,
    WebKitFeature,
    WebKitFeatureList,
    WebKitHitTestResult,
    WebKitNavigationAction,
    WebKitNetworkProxySettings,
    WebKitNetworkSession,
    WebKitPolicyDecision,
    WebKitSettings,
    WebKitURIRequest,
    WebKitURIResponse,
    WebKitUserContentFilter,
    WebKitUserContentFilterStore,
    WebKitUserContentManager,
    WebKitUserScript,
    WebKitWebView,
);

#[repr(C)]
pub struct GError {
    pub domain: GQuark,
    pub code: c_int,
    pub message: *mut c_char,
}

#[repr(C)]
pub struct WebKitColor {
    pub red: c_double,
    pub green: c_double,
    pub blue: c_double,
    pub alpha: c_double,
}

unsafe extern "C" {
    pub fn g_object_new(object_type: GType, first_property: *const c_char, ...) -> GPointer;
    pub fn g_object_ref(object: GPointer) -> GPointer;
    pub fn g_object_unref(object: GPointer);
    pub fn g_type_check_instance_is_a(instance: GPointer, kind: GType) -> GBoolean;
    pub fn g_signal_connect_data(
        instance: GPointer,
        signal: *const c_char,
        handler: Option<GCallback>,
        data: GPointer,
        destroy_data: Option<GClosureNotify>,
        flags: c_uint,
    ) -> c_ulong;
    pub fn g_main_loop_new(context: *mut GMainContext, is_running: GBoolean) -> *mut GMainLoop;
    pub fn g_main_loop_run(main_loop: *mut GMainLoop);
    pub fn g_main_loop_quit(main_loop: *mut GMainLoop);
    pub fn g_main_loop_unref(main_loop: *mut GMainLoop);
    pub fn g_unix_fd_add(
        descriptor: c_int,
        condition: c_uint,
        function: Option<GUnixFDSourceFunc>,
        data: GPointer,
    ) -> c_uint;
    pub fn g_unix_signal_add(
        signal: c_int,
        function: Option<GSourceFunc>,
        data: GPointer,
    ) -> c_uint;
    pub fn g_timeout_add(
        milliseconds: c_uint,
        function: Option<GSourceFunc>,
        data: GPointer,
    ) -> c_uint;
    pub fn g_timeout_add_seconds(
        seconds: c_uint,
        function: Option<GSourceFunc>,
        data: GPointer,
    ) -> c_uint;
    pub fn g_bytes_new(data: *const c_void, size: GSize) -> *mut GBytes;
    pub fn g_bytes_get_data(bytes: *mut GBytes, size: *mut GSize) -> *const c_void;
    pub fn g_bytes_unref(bytes: *mut GBytes);
    pub fn g_error_free(error: *mut GError);
    pub fn g_free(memory: GPointer);
    pub fn g_get_monotonic_time() -> i64;

    pub fn jsc_value_is_string(value: *mut JSCValue) -> GBoolean;
    pub fn jsc_value_to_string(value: *mut JSCValue) -> *mut c_char;

    pub fn soup_message_headers_get_list(
        headers: *mut SoupMessageHeaders,
        name: *const c_char,
    ) -> *const c_char;

    pub fn wpe_display_headless_new() -> *mut WPEDisplay;
    pub fn wpe_view_get_toplevel(view: *mut WPEView) -> *mut WPEToplevel;
    pub fn wpe_view_set_visible(view: *mut WPEView, visible: GBoolean);
    pub fn wpe_view_event(view: *mut WPEView, event: *mut WPEEvent);
    pub fn wpe_view_focus_in(view: *mut WPEView);
    pub fn wpe_view_focus_out(view: *mut WPEView);
    pub fn wpe_toplevel_get_size(toplevel: *mut WPEToplevel, width: *mut c_int, height: *mut c_int);
    pub fn wpe_toplevel_resize(toplevel: *mut WPEToplevel, width: c_int, height: c_int)
    -> GBoolean;
    pub fn wpe_toplevel_scale_changed(toplevel: *mut WPEToplevel, scale: c_double);

    pub fn wpe_event_unref(event: *mut WPEEvent);
    pub fn wpe_event_pointer_button_new(
        kind: c_uint,
        view: *mut WPEView,
        source: c_uint,
        time: c_uint,
        modifiers: c_uint,
        button: c_uint,
        x: c_double,
        y: c_double,
        press_count: c_uint,
    ) -> *mut WPEEvent;
    pub fn wpe_event_pointer_move_new(
        kind: c_uint,
        view: *mut WPEView,
        source: c_uint,
        time: c_uint,
        modifiers: c_uint,
        x: c_double,
        y: c_double,
        delta_x: c_double,
        delta_y: c_double,
    ) -> *mut WPEEvent;
    pub fn wpe_event_scroll_new(
        view: *mut WPEView,
        source: c_uint,
        time: c_uint,
        modifiers: c_uint,
        delta_x: c_double,
        delta_y: c_double,
        precise_deltas: GBoolean,
        is_stop: GBoolean,
        x: c_double,
        y: c_double,
    ) -> *mut WPEEvent;
    pub fn wpe_event_keyboard_new(
        kind: c_uint,
        view: *mut WPEView,
        source: c_uint,
        time: c_uint,
        modifiers: c_uint,
        keycode: c_uint,
        keyval: c_uint,
    ) -> *mut WPEEvent;
    pub fn wpe_buffer_get_width(buffer: *mut WPEBuffer) -> c_int;
    pub fn wpe_buffer_get_height(buffer: *mut WPEBuffer) -> c_int;
    pub fn wpe_buffer_import_to_pixels(
        buffer: *mut WPEBuffer,
        error: *mut *mut GError,
    ) -> *mut GBytes;
    pub fn wpe_buffer_shm_get_type() -> GType;
    pub fn wpe_buffer_shm_get_stride(buffer: *mut WPEBuffer) -> c_uint;

    pub fn webkit_feature_get_identifier(feature: *mut WebKitFeature) -> *const c_char;
    pub fn webkit_feature_list_get(
        list: *mut WebKitFeatureList,
        index: GSize,
    ) -> *mut WebKitFeature;
    pub fn webkit_feature_list_get_length(list: *mut WebKitFeatureList) -> GSize;
    pub fn webkit_feature_list_unref(list: *mut WebKitFeatureList);
    pub fn webkit_settings_new() -> *mut WebKitSettings;
    pub fn webkit_settings_get_all_features() -> *mut WebKitFeatureList;
    pub fn webkit_settings_get_feature_enabled(
        settings: *mut WebKitSettings,
        feature: *mut WebKitFeature,
    ) -> GBoolean;
    pub fn webkit_settings_set_feature_enabled(
        settings: *mut WebKitSettings,
        feature: *mut WebKitFeature,
        enabled: GBoolean,
    );
    pub fn webkit_settings_get_enable_webrtc(settings: *mut WebKitSettings) -> GBoolean;
    pub fn webkit_settings_set_enable_webrtc(settings: *mut WebKitSettings, enabled: GBoolean);
    pub fn webkit_settings_get_enable_media_stream(settings: *mut WebKitSettings) -> GBoolean;
    pub fn webkit_settings_set_enable_media_stream(
        settings: *mut WebKitSettings,
        enabled: GBoolean,
    );
    pub fn webkit_settings_get_javascript_can_open_windows_automatically(
        settings: *mut WebKitSettings,
    ) -> GBoolean;
    pub fn webkit_settings_set_javascript_can_open_windows_automatically(
        settings: *mut WebKitSettings,
        enabled: GBoolean,
    );

    pub fn webkit_network_session_new_ephemeral() -> *mut WebKitNetworkSession;
    pub fn webkit_network_session_is_ephemeral(session: *mut WebKitNetworkSession) -> GBoolean;
    pub fn webkit_network_session_set_proxy_settings(
        session: *mut WebKitNetworkSession,
        mode: c_uint,
        settings: *mut WebKitNetworkProxySettings,
    );
    pub fn webkit_network_proxy_settings_new(
        default_proxy: *const c_char,
        ignored_hosts: *const *const c_char,
    ) -> *mut WebKitNetworkProxySettings;
    pub fn webkit_network_proxy_settings_free(settings: *mut WebKitNetworkProxySettings);
    pub fn webkit_download_cancel(download: GPointer);

    pub fn webkit_user_content_filter_store_new(
        directory: *const c_char,
    ) -> *mut WebKitUserContentFilterStore;
    pub fn webkit_user_content_filter_store_save(
        store: *mut WebKitUserContentFilterStore,
        identifier: *const c_char,
        source: *mut GBytes,
        cancellable: GPointer,
        callback: Option<GAsyncReadyCallback>,
        data: GPointer,
    );
    pub fn webkit_user_content_filter_store_save_finish(
        store: *mut WebKitUserContentFilterStore,
        result: *mut GAsyncResult,
        error: *mut *mut GError,
    ) -> *mut WebKitUserContentFilter;
    pub fn webkit_user_content_filter_unref(filter: *mut WebKitUserContentFilter);
    pub fn webkit_user_content_manager_new() -> *mut WebKitUserContentManager;
    pub fn webkit_user_content_manager_add_filter(
        manager: *mut WebKitUserContentManager,
        filter: *mut WebKitUserContentFilter,
    );
    pub fn webkit_user_content_manager_add_script(
        manager: *mut WebKitUserContentManager,
        script: *mut WebKitUserScript,
    );
    pub fn webkit_user_content_manager_register_script_message_handler(
        manager: *mut WebKitUserContentManager,
        name: *const c_char,
        world_name: *const c_char,
    ) -> GBoolean;

    pub fn webkit_user_script_new(
        source: *const c_char,
        injected_frames: c_uint,
        injection_time: c_uint,
        allow_list: *const *const c_char,
        block_list: *const *const c_char,
    ) -> *mut WebKitUserScript;
    pub fn webkit_user_script_unref(script: *mut WebKitUserScript);

    pub fn webkit_hit_test_result_context_is_link(result: *mut WebKitHitTestResult) -> GBoolean;
    pub fn webkit_hit_test_result_context_is_editable(result: *mut WebKitHitTestResult)
    -> GBoolean;

    pub fn webkit_web_view_evaluate_javascript(
        web_view: *mut WebKitWebView,
        script: *const c_char,
        length: isize,
        world_name: *const c_char,
        source_uri: *const c_char,
        cancellable: GPointer,
        callback: Option<GAsyncReadyCallback>,
        data: GPointer,
    );

    pub fn webkit_policy_decision_use(decision: *mut WebKitPolicyDecision);
    pub fn webkit_policy_decision_ignore(decision: *mut WebKitPolicyDecision);
    pub fn webkit_navigation_policy_decision_get_navigation_action(
        decision: *mut WebKitPolicyDecision,
    ) -> *mut WebKitNavigationAction;
    pub fn webkit_navigation_action_get_request(
        action: *mut WebKitNavigationAction,
    ) -> *mut WebKitURIRequest;
    pub fn webkit_navigation_action_get_navigation_type(
        action: *mut WebKitNavigationAction,
    ) -> c_uint;
    pub fn webkit_uri_request_get_uri(request: *mut WebKitURIRequest) -> *const c_char;
    pub fn webkit_response_policy_decision_get_response(
        decision: *mut WebKitPolicyDecision,
    ) -> *mut WebKitURIResponse;
    pub fn webkit_response_policy_decision_is_mime_type_supported(
        decision: *mut WebKitPolicyDecision,
    ) -> GBoolean;
    pub fn webkit_uri_response_get_uri(response: *mut WebKitURIResponse) -> *const c_char;
    pub fn webkit_uri_response_get_http_headers(
        response: *mut WebKitURIResponse,
    ) -> *mut SoupMessageHeaders;
    pub fn webkit_permission_request_deny(request: GPointer);
    pub fn webkit_network_error_quark() -> GQuark;
    pub fn webkit_policy_error_quark() -> GQuark;

    pub fn webkit_web_view_get_type() -> GType;
    pub fn webkit_web_view_get_wpe_view(web_view: *mut WebKitWebView) -> *mut WPEView;
    pub fn webkit_web_view_get_user_content_manager(
        web_view: *mut WebKitWebView,
    ) -> *mut WebKitUserContentManager;
    pub fn webkit_web_view_set_background_color(
        web_view: *mut WebKitWebView,
        color: *mut WebKitColor,
    );
    pub fn webkit_web_view_get_uri(web_view: *mut WebKitWebView) -> *const c_char;
    pub fn webkit_web_view_load_uri(web_view: *mut WebKitWebView, uri: *const c_char);
    pub fn webkit_web_view_go_back(web_view: *mut WebKitWebView);
    pub fn webkit_web_view_go_forward(web_view: *mut WebKitWebView);
    pub fn webkit_web_view_reload(web_view: *mut WebKitWebView);
}
