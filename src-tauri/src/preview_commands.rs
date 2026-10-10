use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

#[cfg(target_os = "macos")]
use block2::Block;
#[cfg(target_os = "macos")]
use objc2::ffi::{OBJC_ASSOCIATION_RETAIN_NONATOMIC, objc_setAssociatedObject};
#[cfg(target_os = "macos")]
use objc2::rc::Retained;
#[cfg(target_os = "macos")]
use objc2::runtime::{AnyObject, ProtocolObject};
#[cfg(target_os = "macos")]
use objc2::{MainThreadOnly, define_class, msg_send};
#[cfg(target_os = "macos")]
use objc2_foundation::{MainThreadMarker, NSObject, NSObjectProtocol};
#[cfg(target_os = "macos")]
use objc2_web_kit::{
    WKFrameInfo, WKMediaCaptureType, WKPermissionDecision, WKSecurityOrigin, WKUIDelegate,
    WKWebView,
};
use serde::{Deserialize, Serialize};
use shared_types::preview::{
    MAX_PREVIEW_ADAPTER_MESSAGE_BYTES, PREVIEW_ADAPTER_HOST_CAPABILITIES,
    PREVIEW_ADAPTER_PROTOCOL_VERSION, PreviewAdapterEnvelope, PreviewAdapterHostCommand,
    PreviewAdapterSnapshot, PreviewAdapterStatus, PreviewConfigurationOutcome, PreviewConnection,
    PreviewExportOutcome, PreviewIdentity, PreviewIdentityOutcome, PreviewLocalAuthorization,
    PreviewPhase, PreviewProposal, PreviewProposalLayer, PreviewRouteAvailability, PreviewSession,
    PreviewSessionOutcome, PreviewSettingsOutcome, PreviewStartOutcome, PreviewUnavailable,
    StartPreviewRequest, validate_preview_route,
};
use shared_types::repository_configuration::ResolutionContext;
use specta::Type;
use tauri::webview::{NewWindowResponse, PageLoadEvent, WebviewBuilder};
use tauri::{Manager, State, WebviewUrl};
use workspace_runtime::preview::PreviewService;
use workspace_runtime::preview_adapter::{MAX_REACT_SOURCE_PATHS, PreviewAdapterState};

use crate::error::{IpcError, IpcErrorCode};
use crate::ipc::dispatch::{GitOperationKind, repository_scope, run_repository_operation};

pub const PREVIEW_WEBVIEW_LABEL_PREFIX: &str = "preview-session-";
const PREVIEW_WEBVIEW_DIRECTORY: &str = "preview-webviews";
const MAX_SESSION_ID_BYTES: usize = 2048;
const LABEL_RANDOM_BYTES: usize = 16;
#[cfg(all(feature = "wdio-webdriver", debug_assertions))]
const HEX_DIGITS_PER_BYTE: usize = 2;
const ZERO_BOUND: f64 = 0.0;
const MAIN_WINDOW_LABEL: &str = "main";
const PREVIEW_WEBVIEW_REFUSED: &str = "preview webview session is unavailable";
const PREVIEW_WEBVIEW_FAILED: &str = "preview webview operation failed";
const PREVIEW_INVALID_REQUEST: &str = "invalid preview request";
const PREVIEW_HISTORY_BACK: &str = "history.back()";
const PREVIEW_HISTORY_FORWARD: &str = "history.forward()";
const PREVIEW_ADAPTER_SCHEME: &str = "gitvane-preview-adapter";
const PREVIEW_ADAPTER_HOST: &str = "message";
const PREVIEW_ADAPTER_QUERY: &str = "payload";
const PREVIEW_ADAPTER_GLOBAL: &str = "gitvanePreviewAdapter";
const PREVIEW_ADAPTER_EPOCH_EVENT: &str = "gitvane-preview-epoch";
const PREVIEW_ADAPTER_ACK_EVENT: &str = "gitvane-preview-ack";
const PREVIEW_ADAPTER_FOCUS_EVENT: &str = "gitvane-preview-focus";
const PREVIEW_ADAPTER_SOURCES_EVENT: &str = "gitvane-preview-sources";
const MAX_PREVIEW_ADAPTER_PENDING_MESSAGES: usize = 1024;
const PREVIEW_ADAPTER_URL_OVERHEAD_BYTES: usize = 128;
const MAX_PREVIEW_ADAPTER_URL_BYTES: usize =
    MAX_PREVIEW_ADAPTER_MESSAGE_BYTES * 3 + PREVIEW_ADAPTER_URL_OVERHEAD_BYTES;
const PREVIEW_WEBRTC_BLOCK_SCRIPT: &str = r#"
(() => {
  const BlockedPeerConnection = function BlockedPeerConnection() {
    throw new DOMException('GitVane preview blocks WebRTC', 'SecurityError');
  };
  for (const name of ['RTCPeerConnection', 'webkitRTCPeerConnection']) {
    Object.defineProperty(globalThis, name, {
      value: BlockedPeerConnection,
      writable: false,
      configurable: false
    });
  }
})();
"#;
#[cfg(all(feature = "wdio-webdriver", debug_assertions))]
const E2E_PROFILE_ENV: &str = "GITVANE_E2E_PROFILE";
#[cfg(all(feature = "wdio-webdriver", debug_assertions))]
const E2E_PROFILE_ENABLED: &str = "1";
#[cfg(all(feature = "wdio-webdriver", debug_assertions))]
const E2E_PREVIEW_SESSION_ID_ENV: &str = "GITVANE_E2E_PREVIEW_SESSION_ID";
#[cfg(all(feature = "wdio-webdriver", debug_assertions))]
const E2E_PREVIEW_ENDPOINT_ENV: &str = "GITVANE_E2E_PREVIEW_ENDPOINT";
#[cfg(all(feature = "wdio-webdriver", debug_assertions))]
const E2E_PREVIEW_SIZE: f64 = 1.0;
#[cfg(all(feature = "wdio-webdriver", debug_assertions))]
const E2E_PREVIEW_LABEL_PREFIX: &str = "preview-webrtc-fixture-";
#[cfg(all(feature = "wdio-webdriver", debug_assertions))]
const E2E_DRIVER_WINDOW_LABEL: &str = "wdio-preview-driver";
#[cfg(all(feature = "wdio-webdriver", debug_assertions))]
const E2E_DRIVER_CAPABILITY: &str = r#"{"identifier":"wdio-preview-driver","webviews":["wdio-preview-driver"],"permissions":["core:default"]}"#;
const PREVIEW_BLANK_URL: &str = "about:blank";
#[cfg(target_os = "macos")]
const PREVIEW_PERMISSION_SCRIPT: &str = r#"(() => {
  const denied = 'denied';
  if (typeof Notification !== 'undefined') {
    const reject = callback => {
      if (typeof callback === 'function') callback(denied);
      return Promise.resolve(denied);
    };
    const DeniedNotification = function () {
      throw new DOMException('', 'NotAllowedError');
    };
    Object.defineProperties(DeniedNotification, {
      permission: { value: denied },
      requestPermission: { value: reject }
    });
    Object.defineProperty(window, 'Notification', {
      value: DeniedNotification, configurable: false, writable: false
    });
  }
  const geolocation = navigator.geolocation;
  if (geolocation) {
    const permissionDenied = 1;
    const deniedPosition = Object.freeze({ code: permissionDenied, message: '' });
    const reject = (_success, failure) => {
      if (typeof failure === 'function') failure(deniedPosition);
    };
    Object.defineProperties(Object.getPrototypeOf(geolocation), {
      getCurrentPosition: { value: reject, configurable: false, writable: false },
      watchPosition: { value: reject, configurable: false, writable: false }
    });
  }
  if (typeof ServiceWorkerRegistration !== 'undefined') {
    Object.defineProperty(ServiceWorkerRegistration.prototype, 'showNotification', {
      value: () => Promise.reject(new DOMException('', 'NotAllowedError')),
      configurable: false, writable: false
    });
  }
  if (typeof PushManager !== 'undefined') {
    Object.defineProperty(PushManager.prototype, 'subscribe', {
      value: () => Promise.reject(new DOMException('', 'NotAllowedError')),
      configurable: false, writable: false
    });
  }
})();"#;

#[cfg(target_os = "macos")]
static PREVIEW_PERMISSION_DELEGATE_KEY: u8 = 0;

#[cfg(target_os = "macos")]
define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    struct PreviewPermissionDelegate;

    unsafe impl NSObjectProtocol for PreviewPermissionDelegate {}

    impl PreviewPermissionDelegate {
        #[unsafe(method(webView:requestGeolocationPermissionForOrigin:initiatedByFrame:decisionHandler:))]
        fn request_geolocation_permission(
            &self,
            _webview: &WKWebView,
            _origin: &WKSecurityOrigin,
            _frame: &WKFrameInfo,
            decision_handler: &Block<dyn Fn(WKPermissionDecision)>,
        ) {
            deny_preview_permission(decision_handler);
        }
    }

    unsafe impl WKUIDelegate for PreviewPermissionDelegate {
        #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
        fn request_media_capture_permission(
            &self,
            _webview: &WKWebView,
            _origin: &WKSecurityOrigin,
            _frame: &WKFrameInfo,
            _capture_type: WKMediaCaptureType,
            decision_handler: &Block<dyn Fn(WKPermissionDecision)>,
        ) {
            deny_preview_permission(decision_handler);
        }

        #[unsafe(method(webView:requestDeviceOrientationAndMotionPermissionForOrigin:initiatedByFrame:decisionHandler:))]
        fn request_device_motion_permission(
            &self,
            _webview: &WKWebView,
            _origin: &WKSecurityOrigin,
            _frame: &WKFrameInfo,
            decision_handler: &Block<dyn Fn(WKPermissionDecision)>,
        ) {
            deny_preview_permission(decision_handler);
        }
    }
);

#[cfg(target_os = "macos")]
impl PreviewPermissionDelegate {
    fn new(mtm: MainThreadMarker) -> Result<Retained<Self>, IpcError> {
        let delegate = Self::alloc(mtm).set_ivars(());
        let initialized: Option<Retained<Self>> = unsafe { msg_send![super(delegate), init] };
        initialized.ok_or_else(refused)
    }
}

#[cfg(target_os = "macos")]
pub fn deny_preview_permission(decision_handler: &Block<dyn Fn(WKPermissionDecision)>) {
    decision_handler.call((WKPermissionDecision::Deny,));
}

#[cfg(target_os = "macos")]
fn install_preview_permission_handler(
    platform: tauri::webview::PlatformWebview,
) -> Result<(), IpcError> {
    let mtm = MainThreadMarker::new().ok_or_else(failed)?;
    let view = unsafe { platform.inner().cast::<WKWebView>().as_ref() }.ok_or_else(failed)?;
    let delegate = PreviewPermissionDelegate::new(mtm)?;
    let protocol = ProtocolObject::from_ref(&*delegate);
    unsafe {
        objc_setAssociatedObject(
            view as *const WKWebView as *mut AnyObject,
            &PREVIEW_PERMISSION_DELEGATE_KEY as *const u8 as *const std::ffi::c_void,
            Retained::as_ptr(&delegate) as *mut AnyObject,
            OBJC_ASSOCIATION_RETAIN_NONATOMIC,
        );
        view.setUIDelegate(Some(protocol));
    }
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn install_preview_permission_handler(
    _platform: tauri::webview::PlatformWebview,
) -> Result<(), IpcError> {
    Err(refused())
}

#[cfg(target_os = "linux")]
pub fn deny_preview_webkit_permission(deny: impl FnOnce()) -> bool {
    deny();
    true
}

#[cfg(target_os = "linux")]
pub type PreviewPermissionHandler<R> = Box<dyn Fn(&R) -> bool>;

#[cfg(target_os = "linux")]
pub trait PreviewPermissionPlatform {
    type Request: 'static;

    fn connect(&self, handler: PreviewPermissionHandler<Self::Request>);
    fn deny(request: &Self::Request);
}

#[cfg(target_os = "linux")]
struct WebkitPreviewPermissionPlatform(tauri::webview::PlatformWebview);

#[cfg(target_os = "linux")]
impl PreviewPermissionPlatform for WebkitPreviewPermissionPlatform {
    type Request = webkit2gtk::PermissionRequest;

    fn connect(&self, handler: PreviewPermissionHandler<Self::Request>) {
        use webkit2gtk::WebViewExt;

        let _handler =
            self.0.inner().connect_permission_request(move |_, request| handler(request));
    }

    fn deny(request: &Self::Request) {
        use webkit2gtk::PermissionRequestExt;

        request.deny();
    }
}

#[cfg(target_os = "linux")]
pub fn register_preview_permission_handler<P: PreviewPermissionPlatform>(platform: &P) {
    platform.connect(Box::new(|request| deny_preview_webkit_permission(|| P::deny(request))));
}

#[cfg(target_os = "linux")]
fn install_preview_permission_handler(
    platform: tauri::webview::PlatformWebview,
) -> Result<(), IpcError> {
    #[cfg(all(feature = "wdio-webdriver", debug_assertions))]
    {
        use webkit2gtk::{SettingsExt, WebViewExt};

        platform.inner().settings().ok_or_else(failed)?.set_enable_mock_capture_devices(true);
    }
    register_preview_permission_handler(&WebkitPreviewPermissionPlatform(platform));
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewSessionKey {
    pub identity: PreviewIdentity,
    pub generation: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PreviewBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum PreviewNavigation {
    Back,
    Forward,
    Reload,
    Route { path: String },
}

pub struct PreviewWebviews {
    inner: Mutex<PreviewWebviewState>,
}

#[derive(Default)]
struct PreviewWebviewState {
    pending: BTreeMap<PreviewSessionKey, (u64, Option<PreviewBounds>)>,
    open: PreviewOpenRegistry<PreviewWebview>,
}

struct PreviewWebview {
    webview: tauri::Webview,
    data_directory: PathBuf,
    adapter: Arc<Mutex<PreviewAdapterState>>,
    react_adapter: bool,
    owner: PreviewWebviewOwner,
}

pub struct PreviewOpenRegistry<T> {
    entries: BTreeMap<PreviewSessionKey, (String, T)>,
}

impl<T> Default for PreviewOpenRegistry<T> {
    fn default() -> Self {
        Self { entries: BTreeMap::new() }
    }
}

impl<T> PreviewOpenRegistry<T> {
    pub fn register(&mut self, key: PreviewSessionKey, label: String, entry: T) {
        self.entries.insert(key, (label, entry));
    }

    pub fn is_current(&self, key: &PreviewSessionKey, label: &str) -> bool {
        self.entries.get(key).is_some_and(|(current, _)| current == label)
    }

    pub fn take_current(
        &mut self,
        key: &PreviewSessionKey,
        label: Option<&str>,
    ) -> Option<(String, T)> {
        if label.is_some_and(|expected| !self.is_current(key, expected)) {
            return None;
        }
        self.entries.remove(key)
    }

    fn get(&self, key: &PreviewSessionKey) -> Option<&T> {
        self.entries.get(key).map(|(_, entry)| entry)
    }

    fn get_mut(&mut self, key: &PreviewSessionKey) -> Option<&mut T> {
        self.entries.get_mut(key).map(|(_, entry)| entry)
    }

    pub fn keys(&self) -> impl Iterator<Item = &PreviewSessionKey> {
        self.entries.keys()
    }
}

pub fn preview_installation_is_current<T>(
    registry: &PreviewOpenRegistry<T>,
    key: &PreviewSessionKey,
    registration: &str,
) -> bool {
    registry.is_current(key, registration)
}

pub async fn await_preview_installation<'a, T>(
    receiver: tokio::sync::oneshot::Receiver<Result<(), IpcError>>,
    state: &'a Mutex<T>,
    is_current: impl FnOnce(&T) -> bool,
) -> Result<MutexGuard<'a, T>, IpcError> {
    receiver.await.map_err(|_| failed())??;
    let state = state.lock().map_err(|_| failed())?;
    if !is_current(&state) {
        return Err(refused());
    }
    Ok(state)
}

fn unavailable_adapter() -> PreviewAdapterSnapshot {
    PreviewAdapterSnapshot {
        status: PreviewAdapterStatus::Unavailable,
        adapter_name: None,
        adapter_version: None,
        build_mode: None,
        capabilities: Vec::new(),
        instances: Vec::new(),
        route_candidates: Vec::new(),
    }
}

pub fn preview_adapter_navigation_payload(url: &tauri::Url) -> Option<String> {
    if url.as_str().len() > MAX_PREVIEW_ADAPTER_URL_BYTES
        || url.scheme() != PREVIEW_ADAPTER_SCHEME
        || url.host_str() != Some(PREVIEW_ADAPTER_HOST)
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
        || url.path() != "/"
        || url.fragment().is_some()
    {
        return None;
    }
    let mut pairs = url.query_pairs();
    let (name, payload) = pairs.next()?;
    if name != PREVIEW_ADAPTER_QUERY
        || pairs.next().is_some()
        || payload.len() > MAX_PREVIEW_ADAPTER_MESSAGE_BYTES
    {
        return None;
    }
    Some(payload.into_owned())
}

pub fn receive_preview_adapter_navigation(
    adapter: &mut PreviewAdapterState,
    url: &tauri::Url,
    session_id: &str,
    revision: &str,
) -> Option<u64> {
    match preview_adapter_navigation_payload(url) {
        Some(payload) => {
            let acknowledged_epoch = serde_json::from_str::<PreviewAdapterEnvelope>(&payload)
                .ok()
                .filter(|envelope| {
                    envelope.session_id == session_id
                        && envelope.revision == revision
                        && envelope.document_epoch == adapter.document_epoch()
                })
                .map(|envelope| envelope.document_epoch);
            let _ = adapter.accept_raw(&payload, session_id, revision);
            acknowledged_epoch
        }
        None => {
            adapter.invalidate();
            None
        }
    }
}

pub fn preview_focus_script(instance_id: String) -> Result<String, IpcError> {
    let command = serde_json::to_string(&PreviewAdapterHostCommand::Focus { instance_id })
        .map_err(|_| failed())?;
    Ok(format!(
        "window.dispatchEvent(new CustomEvent({PREVIEW_ADAPTER_FOCUS_EVENT:?},{{detail:{command}}}))"
    ))
}

pub fn preview_source_paths_script(
    paths: &[String],
    refresh: bool,
) -> Result<Option<String>, IpcError> {
    if !refresh {
        return Ok(None);
    }
    let source_paths = serde_json::to_string(paths).map_err(|_| failed())?;
    Ok(Some(format!(
        "window.dispatchEvent(new CustomEvent({PREVIEW_ADAPTER_SOURCES_EVENT:?},{{detail:{source_paths}}}))"
    )))
}

struct AdapterBridgeSource<'a> {
    source_paths: &'a [String],
    project_root: &'a str,
    source_prefix: Option<&'a str>,
    revision_files: &'a [String],
    react_adapter: bool,
}

fn adapter_bridge_script(
    session_id: &str,
    revision: &str,
    endpoint: &tauri::Url,
    source: AdapterBridgeSource<'_>,
) -> Result<String, IpcError> {
    let AdapterBridgeSource {
        source_paths,
        project_root,
        source_prefix,
        revision_files,
        react_adapter,
    } = source;
    let config = serde_json::json!({
        "sessionId": session_id,
        "revision": revision,
        "origin": endpoint.origin().ascii_serialization(),
        "protocolVersion": PREVIEW_ADAPTER_PROTOCOL_VERSION,
        "hostCapabilities": PREVIEW_ADAPTER_HOST_CAPABILITIES,
        "epochEvent": PREVIEW_ADAPTER_EPOCH_EVENT,
        "ackEvent": PREVIEW_ADAPTER_ACK_EVENT,
        "global": PREVIEW_ADAPTER_GLOBAL,
        "scheme": PREVIEW_ADAPTER_SCHEME,
        "host": PREVIEW_ADAPTER_HOST,
        "query": PREVIEW_ADAPTER_QUERY,
        "messageLimit": MAX_PREVIEW_ADAPTER_MESSAGE_BYTES,
        "pendingLimit": MAX_PREVIEW_ADAPTER_PENDING_MESSAGES,
        "sourcePaths": source_paths,
        "sourcePathsEvent": PREVIEW_ADAPTER_SOURCES_EVENT,
        "sourcePathLimit": MAX_REACT_SOURCE_PATHS,
        "projectRoot": project_root,
        "focusEvent": PREVIEW_ADAPTER_FOCUS_EVENT,
        "sourcePrefix": source_prefix,
        "revisionFiles": revision_files,
    });
    let install = if react_adapter {
        "installReactPreviewAdapter(window,config)"
    } else {
        "installVuePreviewAdapter(window,config)"
    };
    Ok(format!(
        "{}\n{}\n{}\nif(installPreviewAdapterBridge(window,{config})){{try{{{install}}}catch{{window.gitvanePreviewAdapter.send({{kind:'error'}})}}}}",
        include_str!("preview_adapter_bridge.js"),
        include_str!("../../crates/workspace-runtime/src/preview_react_adapter.js"),
        include_str!("../../crates/workspace-runtime/src/vue_preview_adapter.js")
    ))
}

pub fn preview_adapter_ack_script(epoch: u64) -> String {
    format!(
        "window.dispatchEvent(new CustomEvent({PREVIEW_ADAPTER_ACK_EVENT:?},{{detail:{epoch}}}))"
    )
}

pub fn preview_adapter_epoch_script(epoch: u64) -> String {
    format!(
        "window.dispatchEvent(new CustomEvent({PREVIEW_ADAPTER_EPOCH_EVENT:?},{{detail:{epoch}}}))"
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreviewWebviewOwner(u64);

impl PreviewWebviewOwner {
    pub fn new(generation: u64) -> Self {
        Self(generation)
    }

    pub fn can_claim(self, generation: u64) -> bool {
        generation >= self.0
    }

    pub fn claim(&mut self, generation: u64) -> bool {
        if !self.can_claim(generation) {
            return false;
        }
        self.0 = generation;
        true
    }

    pub fn owns(self, generation: u64) -> bool {
        self.0 == generation
    }
}

impl Default for PreviewWebviews {
    fn default() -> Self {
        Self { inner: Mutex::new(PreviewWebviewState::default()) }
    }
}

fn refused() -> IpcError {
    IpcError {
        code: IpcErrorCode::Refused,
        message: PREVIEW_WEBVIEW_REFUSED.to_owned(),
        refusal: None,
        remote_connect: None,
        remote_clone: None,
        source: None,
    }
}

fn failed() -> IpcError {
    IpcError {
        code: IpcErrorCode::Internal,
        message: PREVIEW_WEBVIEW_FAILED.to_owned(),
        refusal: None,
        remote_connect: None,
        remote_clone: None,
        source: None,
    }
}

pub fn preview_session_key(session_id: &str) -> Result<PreviewSessionKey, IpcError> {
    if session_id.len() > MAX_SESSION_ID_BYTES {
        return Err(refused());
    }
    let key: PreviewSessionKey = serde_json::from_str(session_id).map_err(|_| refused())?;
    key.identity.validate().map_err(|_| refused())?;
    Ok(key)
}

pub fn preview_navigation_allowed(endpoint: &tauri::Url, requested: &tauri::Url) -> bool {
    endpoint.scheme() == "http"
        && endpoint.host_str() == Some("127.0.0.1")
        && endpoint.port().is_some()
        && requested.scheme() == endpoint.scheme()
        && requested.host_str() == endpoint.host_str()
        && requested.port() == endpoint.port()
        && requested.username().is_empty()
        && requested.password().is_none()
}

pub fn preview_route_url(endpoint: &tauri::Url, path: &str) -> Result<tauri::Url, IpcError> {
    validate_preview_route(path).map_err(|_| refused())?;
    let mut requested = endpoint.clone();
    requested.set_path(path);
    if !preview_navigation_allowed(endpoint, &requested) {
        return Err(refused());
    }
    Ok(requested)
}

pub fn preview_route_probe_availability(
    result: shared_errors::Result<Option<u16>>,
) -> Result<PreviewRouteAvailability, IpcError> {
    result?.map(providers::preview_route::preview_route_status).ok_or_else(refused)
}

pub fn preview_repository_admission<T>(
    admitted: Result<T, IpcError>,
) -> Result<Option<T>, IpcError> {
    match admitted {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code == IpcErrorCode::RepositoryPathUnavailable => Ok(None),
        Err(error) => Err(error),
    }
}

pub fn validate_preview_start_request(request: &StartPreviewRequest) -> Result<(), IpcError> {
    request.validate().map_err(|_| {
        IpcError::from(shared_errors::Error::Validation {
            reason: PREVIEW_INVALID_REQUEST.to_owned(),
        })
    })
}

pub fn clamp_preview_bounds(
    bounds: PreviewBounds,
    window_width: f64,
    window_height: f64,
) -> Option<PreviewBounds> {
    if ![bounds.x, bounds.y, bounds.width, bounds.height, window_width, window_height]
        .iter()
        .all(|value| value.is_finite())
        || bounds.width <= ZERO_BOUND
        || bounds.height <= ZERO_BOUND
        || window_width <= ZERO_BOUND
        || window_height <= ZERO_BOUND
    {
        return None;
    }
    let x = bounds.x.clamp(ZERO_BOUND, window_width);
    let y = bounds.y.clamp(ZERO_BOUND, window_height);
    let right = (bounds.x + bounds.width).clamp(ZERO_BOUND, window_width);
    let bottom = (bounds.y + bounds.height).clamp(ZERO_BOUND, window_height);
    let width = right - x;
    let height = bottom - y;
    if width <= ZERO_BOUND || height <= ZERO_BOUND {
        return None;
    }
    Some(PreviewBounds { x, y, width, height })
}

pub fn preview_session_is_live(key: &PreviewSessionKey, session: &PreviewSession) -> bool {
    session.generation == key.generation
        && session.identity == key.identity
        && matches!(session.phase, PreviewPhase::Running | PreviewPhase::Ready)
        && session.connection == PreviewConnection::Connected
        && session.endpoint.is_some()
}

fn live_endpoint(
    key: &PreviewSessionKey,
    service: &PreviewService,
) -> Result<tauri::Url, IpcError> {
    #[cfg(all(feature = "wdio-webdriver", debug_assertions))]
    if let Some(endpoint) = wdio_fixture_endpoint(key, service)? {
        return Ok(endpoint);
    }
    let repository_path =
        service.recorded_repository_path(key.identity.clone()).map_err(|_| refused())?;
    repository_scope()
        .require_granted_repository_path(Path::new(&repository_path))
        .map_err(|_| refused())?;
    repository_scope().admit(Path::new(&repository_path)).map_err(|_| refused())?;
    let outcome = service.session(key.identity.clone()).map_err(|_| refused())?;
    let PreviewSessionOutcome::Session(session) = outcome else { return Err(refused()) };
    if !preview_session_is_live(key, &session) {
        return Err(refused());
    }
    let endpoint = session.endpoint.ok_or_else(refused)?;
    let url = endpoint.parse::<tauri::Url>().map_err(|_| refused())?;
    if !preview_navigation_allowed(&url, &url) {
        return Err(refused());
    }
    Ok(url)
}

#[cfg(all(feature = "wdio-webdriver", debug_assertions))]
fn wdio_fixture_endpoint(
    key: &PreviewSessionKey,
    service: &PreviewService,
) -> Result<Option<tauri::Url>, IpcError> {
    if !std::env::var(E2E_PROFILE_ENV).is_ok_and(|value| value == E2E_PROFILE_ENABLED) {
        return Ok(None);
    }
    let session_id = match std::env::var(E2E_PREVIEW_SESSION_ID_ENV) {
        Ok(value) => value,
        Err(std::env::VarError::NotPresent) => return Ok(None),
        Err(_) => return Err(refused()),
    };
    if preview_session_key(&session_id)? != *key {
        return Ok(None);
    }
    let endpoint = std::env::var(E2E_PREVIEW_ENDPOINT_ENV).map_err(|_| refused())?;
    let outcome = service.session(key.identity.clone()).map_err(|_| refused())?;
    let PreviewSessionOutcome::Session(session) = outcome else {
        return Err(refused());
    };
    if !preview_session_is_live(key, &session)
        || session.endpoint.as_deref() != Some(endpoint.as_str())
    {
        return Err(refused());
    }
    let url = endpoint.parse::<tauri::Url>().map_err(|_| refused())?;
    if !preview_navigation_allowed(&url, &url) {
        return Err(refused());
    }
    Ok(Some(url))
}

fn main_window(app: &tauri::AppHandle) -> Result<tauri::Window, IpcError> {
    app.get_window(MAIN_WINDOW_LABEL).ok_or_else(refused)
}

fn window_bounds(app: &tauri::AppHandle, bounds: PreviewBounds) -> Result<PreviewBounds, IpcError> {
    let window = main_window(app)?;
    let scale = window.scale_factor().map_err(|_| failed())?;
    let size = window.inner_size().map_err(|_| failed())?.to_logical::<f64>(scale);
    clamp_preview_bounds(bounds, size.width, size.height).ok_or_else(refused)
}

fn close_registered(
    state: &mut PreviewWebviewState,
    key: &PreviewSessionKey,
    label: Option<&str>,
    service: &PreviewService,
) -> Result<bool, IpcError> {
    let Some((registered_label, entry)) = state.open.take_current(key, label) else {
        if label.is_none() {
            state.pending.remove(key);
        }
        return Ok(false);
    };
    if service.invalidate_adapter(key.identity.clone(), key.generation).is_err() {
        state.open.register(key.clone(), registered_label, entry);
        return Err(failed());
    }
    if entry.webview.close().is_err() {
        state.open.register(key.clone(), registered_label, entry);
        return Err(failed());
    }
    state.pending.remove(key);
    match std::fs::remove_dir_all(&entry.data_directory) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(_) => Err(failed()),
    }
}

fn close_other_revisions(
    webviews: &PreviewWebviews,
    identity: &PreviewIdentity,
    live_generation: Option<u64>,
    service: &PreviewService,
) -> Result<(), IpcError> {
    let mut state = webviews.inner.lock().map_err(|_| failed())?;
    state
        .pending
        .retain(|key, _| &key.identity != identity || Some(key.generation) == live_generation);
    let keys: Vec<_> = state
        .open
        .keys()
        .filter(|key| &key.identity == identity && Some(key.generation) != live_generation)
        .cloned()
        .collect();
    for key in keys {
        close_registered(&mut state, &key, None, service)?;
    }
    Ok(())
}

fn label(prefix: &str) -> Result<String, IpcError> {
    let mut random = [0_u8; LABEL_RANDOM_BYTES];
    getrandom::fill(&mut random).map_err(|_| failed())?;
    let mut label = prefix.to_owned();
    for byte in random {
        label.push_str(&format!("{byte:02x}"));
    }
    Ok(label)
}

#[cfg(all(feature = "wdio-webdriver", debug_assertions))]
fn preview_webview_builder(
    label: String,
    bootstrap: tauri::Url,
    data_directory: PathBuf,
    endpoint: tauri::Url,
) -> WebviewBuilder<tauri::Wry> {
    WebviewBuilder::new(label, WebviewUrl::External(bootstrap))
        .data_directory(data_directory)
        .incognito(true)
        .initialization_script_for_all_frames(PREVIEW_WEBRTC_BLOCK_SCRIPT)
        .on_navigation(move |url| preview_navigation_allowed(&endpoint, url))
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .on_download(|_, _| false)
}

#[tauri::command]
#[specta::specta]
pub async fn set_preview_viewport(
    session_id: String,
    bounds: Option<PreviewBounds>,
    owner: u64,
    app: tauri::AppHandle,
    service: State<'_, Arc<PreviewService>>,
    webviews: State<'_, PreviewWebviews>,
) -> Result<(), IpcError> {
    let key = preview_session_key(&session_id)?;
    if let Err(error) = live_endpoint(&key, &service) {
        let mut state = webviews.inner.lock().map_err(|_| failed())?;
        close_registered(&mut state, &key, None, &service)?;
        return Err(error);
    }
    let bounds = bounds.map(|bounds| window_bounds(&app, bounds)).transpose()?;
    let mut state = webviews.inner.lock().map_err(|_| failed())?;
    if state.pending.get(&key).is_some_and(|(current, _)| owner < *current) {
        return Err(refused());
    }
    if let Some(entry) = state.open.get_mut(&key) {
        if !entry.owner.can_claim(owner) {
            return Err(refused());
        }
        if let Some(bounds) = bounds {
            entry
                .webview
                .set_bounds(tauri::Rect {
                    position: tauri::Position::Logical(tauri::LogicalPosition::new(
                        bounds.x, bounds.y,
                    )),
                    size: tauri::Size::Logical(tauri::LogicalSize::new(
                        bounds.width,
                        bounds.height,
                    )),
                })
                .map_err(|_| failed())?;
            entry.webview.show().map_err(|_| failed())?;
        } else {
            entry.webview.hide().map_err(|_| failed())?;
        }
        entry.owner.claim(owner);
    }
    if let Some(bounds) = bounds {
        state.pending.insert(key, (owner, Some(bounds)));
    } else if let Some((current, _)) = state.pending.get_mut(&key) {
        *current = owner;
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn open_preview_webview(
    session_id: String,
    owner: u64,
    changed_paths: Vec<String>,
    app: tauri::AppHandle,
    service: State<'_, Arc<PreviewService>>,
    webviews: State<'_, PreviewWebviews>,
) -> Result<(), IpcError> {
    let key = preview_session_key(&session_id)?;
    let endpoint = live_endpoint(&key, &service)?;
    let expected_endpoint = endpoint.clone();
    let window = main_window(&app)?;
    let (webview, label, bootstrap) = {
        let mut state = webviews.inner.lock().map_err(|_| failed())?;
        if state.pending.get(&key).is_none_or(|(current, _)| *current != owner) {
            return Err(refused());
        }
        if let Some(entry) = state.open.get_mut(&key) {
            if !entry.owner.claim(owner) {
                return Err(refused());
            }
            if entry.react_adapter {
                let (source_paths, refresh) = {
                    let mut adapter = entry.adapter.lock().map_err(|_| failed())?;
                    adapter.source_paths(&changed_paths).map_err(|_| refused())?
                };
                if let Some(script) = preview_source_paths_script(&source_paths, refresh)? {
                    entry.webview.eval(script).map_err(|_| failed())?;
                }
            }
            return Ok(());
        }
        let bootstrap = service
            .bootstrap_url(&key.identity, key.generation)
            .map_err(|_| refused())?
            .ok_or_else(refused)?
            .parse::<tauri::Url>()
            .map_err(|_| refused())?;
        if !preview_navigation_allowed(&endpoint, &bootstrap) {
            return Err(refused());
        }
        let bounds = state.pending.get(&key).and_then(|(_, bounds)| *bounds).ok_or_else(refused)?;
        let (adapter_state, source_prefix, revision_files, source_paths, react_adapter) =
            match service.live_adapter_source(&key.identity, key.generation) {
                Ok(Some(source)) => {
                    let react_adapter = source.revision_files.is_empty();
                    let (adapter, source_paths) = if react_adapter {
                        PreviewAdapterState::with_initial_source_paths(
                            Some(source.root),
                            &changed_paths,
                        )
                    } else {
                        (
                            PreviewAdapterState::for_revision(
                                source.root,
                                source.revision_files.clone(),
                            ),
                            Vec::new(),
                        )
                    };
                    (
                        adapter,
                        Some(source.source_prefix),
                        source.revision_files,
                        source_paths,
                        react_adapter,
                    )
                }
                Ok(None) | Err(_) => {
                    (PreviewAdapterState::unavailable(), None, Vec::new(), Vec::new(), false)
                }
            };
        let project_root = match source_prefix.as_deref() {
            Some("") => ".",
            Some(prefix) => prefix.trim_end_matches('/'),
            None => "",
        };
        let adapter = Arc::new(Mutex::new(adapter_state));
        let adapter_receiver = Arc::clone(&adapter);
        let adapter_loader = Arc::clone(&adapter);
        let navigation_service = Arc::clone(&service);
        let load_service = Arc::clone(&service);
        let navigation_key = key.clone();
        let load_key = key.clone();
        let adapter_session_id = session_id.clone();
        let bridge = adapter_bridge_script(
            &session_id,
            &key.identity.revision,
            &endpoint,
            AdapterBridgeSource {
                source_paths: &source_paths,
                project_root,
                source_prefix: source_prefix.as_deref(),
                revision_files: &revision_files,
                react_adapter,
            },
        )?;
        let label = label(PREVIEW_WEBVIEW_LABEL_PREFIX)?;
        let adapter_label = label.clone();
        let adapter_app = app.clone();
        let data_directory = app
            .path()
            .app_local_data_dir()
            .map_err(|_| failed())?
            .join(PREVIEW_WEBVIEW_DIRECTORY)
            .join(&label);
        std::fs::create_dir_all(&data_directory).map_err(|_| failed())?;
        let navigation_origin = endpoint.clone();
        let blank = PREVIEW_BLANK_URL.parse::<tauri::Url>().map_err(|_| failed())?;
        let builder = WebviewBuilder::new(label.clone(), WebviewUrl::External(blank))
        .data_directory(data_directory.clone())
        .incognito(true)
        .initialization_script_for_all_frames(PREVIEW_WEBRTC_BLOCK_SCRIPT)
        .initialization_script(bridge)
        .on_navigation(move |url| {
            if url.scheme() == PREVIEW_ADAPTER_SCHEME {
                let origin_allowed = adapter_app.get_webview(&adapter_label).is_some_and(|webview| {
                    webview.url().is_ok_and(|current| preview_navigation_allowed(&navigation_origin, &current))
                });
                if origin_allowed && matches!(live_endpoint(&navigation_key, &navigation_service), Ok(current) if current == navigation_origin)
                    && let Ok(mut state) = adapter_receiver.lock() {
                        let acknowledged_epoch = receive_preview_adapter_navigation(
                            &mut state,
                            url,
                            &adapter_session_id,
                            &navigation_key.identity.revision,
                        );
                        drop(state);
                        if let Some(epoch) = acknowledged_epoch {
                            let delivered = adapter_app
                                .get_webview(&adapter_label)
                                .is_some_and(|webview| webview.eval(preview_adapter_ack_script(epoch)).is_ok());
                            if !delivered {
                                let mut state = match adapter_receiver.lock() {
                                    Ok(state) => state,
                                    Err(poisoned) => poisoned.into_inner(),
                                };
                                state.invalidate();
                            }
                        }
                }
                return false;
            }
            let allowed = url.as_str() == PREVIEW_BLANK_URL
                || preview_navigation_allowed(&navigation_origin, url);
            if allowed {
                return adapter_receiver
                    .lock()
                    .is_ok_and(|mut state| state.advance_document().is_ok());
            }
            allowed
        })
        .on_page_load(move |webview, payload| {
            if !preview_navigation_allowed(&endpoint, payload.url())
                || !matches!(live_endpoint(&load_key, &load_service), Ok(current) if current == endpoint)
            {
                return;
            }
            if let Ok(mut state) = adapter_loader.lock() {
                match payload.event() {
                    PageLoadEvent::Started => {
                        if state.advance_document().is_err() {
                            state.invalidate();
                        }
                    }
                    PageLoadEvent::Finished => {
                        if matches!(webview.url(), Ok(current) if current == *payload.url()) {
                            let sources = preview_source_paths_script(state.document_source_paths(), true);
                            match sources {
                                Ok(Some(script)) if webview.eval(script.as_str()).is_ok()
                                    && webview.eval(preview_adapter_epoch_script(state.document_epoch())).is_ok() => {}
                                Ok(_) | Err(_) => state.invalidate(),
                            }
                        }
                    }
                }
            }
        })
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .on_download(|_, _| false);
        #[cfg(target_os = "macos")]
        let builder = builder.initialization_script_for_all_frames(PREVIEW_PERMISSION_SCRIPT);
        let result = window.add_child(
            builder,
            tauri::LogicalPosition::new(bounds.x, bounds.y),
            tauri::LogicalSize::new(bounds.width, bounds.height),
        );
        let webview = match result {
            Ok(webview) => webview,
            Err(_) => {
                std::fs::remove_dir_all(&data_directory).map_err(|_| failed())?;
                return Err(failed());
            }
        };
        state.open.register(
            key.clone(),
            label.clone(),
            PreviewWebview {
                webview: webview.clone(),
                data_directory,
                adapter,
                react_adapter,
                owner: PreviewWebviewOwner::new(owner),
            },
        );
        (webview, label, bootstrap)
    };
    let (sender, receiver) = tokio::sync::oneshot::channel();
    if webview
        .with_webview(move |platform| {
            let installation = install_preview_permission_handler(platform);
            let _send_result = sender.send(installation);
        })
        .is_err()
    {
        close_registered(
            &mut *webviews.inner.lock().map_err(|_| failed())?,
            &key,
            Some(&label),
            &service,
        )?;
        return Err(failed());
    }
    let mut state = match await_preview_installation(receiver, &webviews.inner, |state| {
        preview_installation_is_current(&state.open, &key, &label)
            && state.pending.get(&key).is_some_and(|(current, _)| *current == owner)
    })
    .await
    {
        Ok(state) => state,
        Err(error) => {
            close_registered(
                &mut *webviews.inner.lock().map_err(|_| failed())?,
                &key,
                Some(&label),
                &service,
            )?;
            return Err(error);
        }
    };
    if !matches!(live_endpoint(&key, &service), Ok(current) if current == expected_endpoint) {
        close_registered(&mut state, &key, Some(&label), &service)?;
        return Err(refused());
    }
    if webview.navigate(bootstrap).is_err() {
        close_registered(&mut state, &key, Some(&label), &service)?;
        return Err(failed());
    }
    if !matches!(live_endpoint(&key, &service), Ok(current) if current == expected_endpoint) {
        close_registered(&mut state, &key, Some(&label), &service)?;
        return Err(refused());
    }
    Ok(())
}

#[cfg(all(feature = "wdio-webdriver", debug_assertions))]
#[tauri::command]
pub async fn open_preview_wdio_driver(app: tauri::AppHandle) -> Result<String, IpcError> {
    if !std::env::var(E2E_PROFILE_ENV).is_ok_and(|value| value == E2E_PROFILE_ENABLED) {
        return Err(refused());
    }
    if app.get_webview_window(E2E_DRIVER_WINDOW_LABEL).is_none() {
        app.add_capability(E2E_DRIVER_CAPABILITY).map_err(|_| failed())?;
        tauri::WebviewWindowBuilder::new(
            &app,
            E2E_DRIVER_WINDOW_LABEL,
            WebviewUrl::App("index.html".into()),
        )
        .build()
        .map_err(|_| failed())?;
    }
    Ok(E2E_DRIVER_WINDOW_LABEL.to_owned())
}

#[cfg(all(feature = "wdio-webdriver", debug_assertions))]
#[tauri::command]
pub async fn open_preview_webrtc_fixture(
    url: String,
    app: tauri::AppHandle,
) -> Result<String, IpcError> {
    if !std::env::var(E2E_PROFILE_ENV).is_ok_and(|value| value == E2E_PROFILE_ENABLED) {
        return Err(refused());
    }
    let endpoint = url.parse::<tauri::Url>().map_err(|_| refused())?;
    if !preview_navigation_allowed(&endpoint, &endpoint) {
        return Err(refused());
    }
    let window = main_window(&app)?;
    let label = label(E2E_PREVIEW_LABEL_PREFIX)?;
    let data_directory = app
        .path()
        .app_local_data_dir()
        .map_err(|_| failed())?
        .join(PREVIEW_WEBVIEW_DIRECTORY)
        .join(&label);
    std::fs::create_dir_all(&data_directory).map_err(|_| failed())?;
    let builder =
        preview_webview_builder(label.clone(), endpoint.clone(), data_directory.clone(), endpoint);
    if window
        .add_child(
            builder,
            tauri::LogicalPosition::new(ZERO_BOUND, ZERO_BOUND),
            tauri::LogicalSize::new(E2E_PREVIEW_SIZE, E2E_PREVIEW_SIZE),
        )
        .is_err()
    {
        std::fs::remove_dir_all(&data_directory).map_err(|_| failed())?;
        return Err(failed());
    }
    Ok(label)
}

#[cfg(all(feature = "wdio-webdriver", debug_assertions))]
#[tauri::command]
pub async fn close_preview_webrtc_fixture(
    label: String,
    app: tauri::AppHandle,
) -> Result<(), IpcError> {
    if !std::env::var(E2E_PROFILE_ENV).is_ok_and(|value| value == E2E_PROFILE_ENABLED)
        || label.len() != E2E_PREVIEW_LABEL_PREFIX.len() + LABEL_RANDOM_BYTES * HEX_DIGITS_PER_BYTE
        || !label.starts_with(E2E_PREVIEW_LABEL_PREFIX)
        || !label[E2E_PREVIEW_LABEL_PREFIX.len()..].bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Err(refused());
    }
    let webview = app.get_webview(&label).ok_or_else(refused)?;
    webview.close().map_err(|_| failed())?;
    let data_directory = app
        .path()
        .app_local_data_dir()
        .map_err(|_| failed())?
        .join(PREVIEW_WEBVIEW_DIRECTORY)
        .join(label);
    std::fs::remove_dir_all(data_directory).map_err(|_| failed())
}

#[tauri::command]
#[specta::specta]
pub async fn navigate_preview(
    session_id: String,
    direction: PreviewNavigation,
    service: State<'_, Arc<PreviewService>>,
    webviews: State<'_, PreviewWebviews>,
) -> Result<PreviewRouteAvailability, IpcError> {
    let key = preview_session_key(&session_id)?;
    let endpoint = match live_endpoint(&key, &service) {
        Ok(endpoint) => endpoint,
        Err(error) => {
            let mut state = webviews.inner.lock().map_err(|_| failed())?;
            close_registered(&mut state, &key, None, &service)?;
            return Err(error);
        }
    };
    if let PreviewNavigation::Route { path } = &direction {
        let requested = preview_route_url(&endpoint, path)?;
        let availability = preview_route_probe_availability(service.probe_route(
            &key.identity,
            key.generation,
            path,
        ))?;
        if live_endpoint(&key, &service)? != endpoint {
            return Err(refused());
        }
        let state = webviews.inner.lock().map_err(|_| failed())?;
        let entry = state.open.get(&key).ok_or_else(refused)?;
        entry.webview.navigate(requested).map_err(|_| failed())?;
        return Ok(availability);
    }
    let state = webviews.inner.lock().map_err(|_| failed())?;
    let entry = state.open.get(&key).ok_or_else(refused)?;
    match direction {
        PreviewNavigation::Back => entry.webview.eval(PREVIEW_HISTORY_BACK),
        PreviewNavigation::Forward => entry.webview.eval(PREVIEW_HISTORY_FORWARD),
        PreviewNavigation::Reload => {
            entry
                .adapter
                .lock()
                .map_err(|_| failed())?
                .advance_document()
                .map_err(|_| refused())?;
            entry.webview.reload()
        }
        PreviewNavigation::Route { .. } => return Err(refused()),
    }
    .map_err(|_| failed())?;
    Ok(PreviewRouteAvailability::Unknown)
}

#[tauri::command]
#[specta::specta]
pub async fn get_preview_adapter(
    session_id: String,
    changed_paths: Option<Vec<String>>,
    service: State<'_, Arc<PreviewService>>,
    webviews: State<'_, PreviewWebviews>,
) -> Result<PreviewAdapterSnapshot, IpcError> {
    let Ok(key) = preview_session_key(&session_id) else { return Ok(unavailable_adapter()) };
    if live_endpoint(&key, &service).is_err() {
        return Ok(unavailable_adapter());
    }
    let state = webviews.inner.lock().map_err(|_| failed())?;
    let Some(entry) = state.open.get(&key) else { return Ok(unavailable_adapter()) };
    let adapter = entry.adapter.lock().map_err(|_| failed())?.snapshot();
    match service.publish_adapter(key.identity, key.generation, adapter, changed_paths) {
        Ok(Some(snapshot)) => Ok(snapshot),
        Ok(None) | Err(_) => Ok(unavailable_adapter()),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn focus_preview_instance(
    session_id: String,
    instance_id: String,
    service: State<'_, Arc<PreviewService>>,
    webviews: State<'_, PreviewWebviews>,
) -> Result<(), IpcError> {
    let key = preview_session_key(&session_id)?;
    live_endpoint(&key, &service)?;
    let state = webviews.inner.lock().map_err(|_| failed())?;
    let entry = state.open.get(&key).ok_or_else(refused)?;
    entry.adapter.lock().map_err(|_| failed())?.can_focus(&instance_id).map_err(|_| refused())?;
    entry.webview.eval(preview_focus_script(instance_id)?).map_err(|_| failed())
}

#[tauri::command]
#[specta::specta]
pub async fn close_preview_webview(
    session_id: String,
    owner: u64,
    service: State<'_, Arc<PreviewService>>,
    webviews: State<'_, PreviewWebviews>,
) -> Result<(), IpcError> {
    let key = preview_session_key(&session_id)?;
    let live = live_endpoint(&key, &service);
    let mut state = webviews.inner.lock().map_err(|_| failed())?;
    if state.open.get(&key).is_some_and(|entry| !entry.owner.owns(owner))
        || state.pending.get(&key).is_some_and(|(current, _)| *current != owner)
    {
        return Ok(());
    }
    if close_registered(&mut state, &key, None, &service)? {
        live.map(|_| ())
    } else {
        Err(refused())
    }
}

#[tauri::command]
#[specta::specta]
pub async fn save_preview_proposal(
    identity: PreviewIdentity,
    layers: Vec<PreviewProposalLayer>,
    context: ResolutionContext,
    expected_prior_digest: Option<String>,
    service: State<'_, Arc<PreviewService>>,
) -> Result<String, IpcError> {
    service.save_proposals(identity, layers, context, expected_prior_digest).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn read_preview_configuration_source(
    repository_path: String,
    identity: PreviewIdentity,
    detection_only: bool,
    service: State<'_, Arc<PreviewService>>,
) -> Result<PreviewConfigurationOutcome, IpcError> {
    repository_scope().require_granted_repository_path(Path::new(&repository_path))?;
    if let Err(error) =
        run_repository_operation(repository_path.clone(), GitOperationKind::Read, || Ok(())).await
    {
        return match error {
            error if error.code.is_repository_loss() => {
                Ok(PreviewConfigurationOutcome::Unavailable(PreviewUnavailable::Repository))
            }
            error => Err(error),
        };
    }
    let context = match service.configuration_context(&repository_path, &identity).await {
        Ok(context) => context,
        Err(reason) => {
            if let Err(error) =
                run_repository_operation(repository_path.clone(), GitOperationKind::Read, || Ok(()))
                    .await
            {
                return match error {
                    error if error.code.is_repository_loss() => {
                        Ok(PreviewConfigurationOutcome::Unavailable(PreviewUnavailable::Repository))
                    }
                    error => Err(error),
                };
            }
            return Ok(PreviewConfigurationOutcome::Unavailable(reason));
        }
    };
    let path = repository_path.clone();
    let service = Arc::clone(&service);
    match run_repository_operation(repository_path, GitOperationKind::Read, move || {
        Ok(service.configuration_source(&path, &identity, &context, detection_only))
    })
    .await
    {
        Err(error) if error.code.is_repository_loss() => {
            Ok(PreviewConfigurationOutcome::Unavailable(PreviewUnavailable::Repository))
        }
        outcome => outcome,
    }
}

#[tauri::command]
#[specta::specta]
pub fn export_preview_configuration(proposal: PreviewProposal) -> Result<String, IpcError> {
    workspace_runtime::preview_configuration::export_preview_yaml(&proposal).map_err(|_| refused())
}

#[tauri::command]
#[specta::specta]
pub async fn write_preview_configuration(
    repository_path: String,
    proposal: PreviewProposal,
) -> Result<PreviewExportOutcome, IpcError> {
    repository_scope().require_granted_repository_path(Path::new(&repository_path))?;
    let path = repository_path.clone();
    match run_repository_operation(repository_path, GitOperationKind::Mutation, move || {
        Ok(workspace_runtime::preview_configuration::write_preview_configuration(&path, &proposal))
    })
    .await
    {
        Err(error) if error.code.is_repository_loss() => {
            Ok(PreviewExportOutcome::Unavailable(PreviewUnavailable::Repository))
        }
        outcome => outcome,
    }
}

#[tauri::command]
#[specta::specta]
pub async fn authorize_preview_configuration(
    identity: PreviewIdentity,
    authorization: PreviewLocalAuthorization,
    service: State<'_, Arc<PreviewService>>,
) -> Result<(), IpcError> {
    service.authorize(identity, authorization).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn revoke_preview_authorization(
    identity: PreviewIdentity,
    service: State<'_, Arc<PreviewService>>,
) -> Result<(), IpcError> {
    service.revoke_authorization(identity).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn approve_preview_configuration(
    identity: PreviewIdentity,
    expected_proposal_digest: String,
    service: State<'_, Arc<PreviewService>>,
) -> Result<(), IpcError> {
    service.approve(identity, expected_proposal_digest).map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_preview_configuration(
    identity: PreviewIdentity,
    service: State<'_, Arc<PreviewService>>,
) -> Result<PreviewSettingsOutcome, IpcError> {
    Ok(service.settings_outcome(identity))
}

#[tauri::command]
#[specta::specta]
pub async fn resolve_preview_identity(
    repository_path: String,
    pull_request_id: String,
    revision: String,
    service: State<'_, Arc<PreviewService>>,
) -> Result<PreviewIdentityOutcome, IpcError> {
    repository_scope().require_granted_repository_path(Path::new(&repository_path))?;
    let path = repository_path.clone();
    let common = run_repository_operation(repository_path, GitOperationKind::Read, move || {
        git_engine::repository_identity(&path)
    })
    .await;
    match common {
        Ok(common) => Ok(service.resolve_identity(&common, &pull_request_id, &revision).await),
        Err(error) => preview_identity_repository_error(error),
    }
}

pub fn preview_identity_repository_error(
    error: IpcError,
) -> Result<PreviewIdentityOutcome, IpcError> {
    if error.code.is_repository_loss() {
        Ok(PreviewIdentityOutcome::Unavailable(PreviewUnavailable::Repository))
    } else {
        Err(error)
    }
}

pub fn preview_start_admission(
    admission: Result<(), IpcError>,
) -> Result<Option<PreviewStartOutcome>, IpcError> {
    match admission {
        Ok(()) => Ok(None),
        Err(error) if error.code.is_repository_loss() => {
            Ok(Some(PreviewStartOutcome::Unavailable(PreviewUnavailable::Repository)))
        }
        Err(error) => Err(error),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn start_preview(
    request: StartPreviewRequest,
    service: State<'_, Arc<PreviewService>>,
) -> Result<PreviewStartOutcome, IpcError> {
    validate_preview_start_request(&request)?;
    repository_scope().require_granted_repository_path(Path::new(&request.repository_path))?;
    if let Some(outcome) = preview_start_admission(
        run_repository_operation(
            request.repository_path.clone(),
            GitOperationKind::Read,
            || Ok(()),
        )
        .await,
    )? {
        return Ok(outcome);
    }
    service.start(request).await.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn get_preview_session(
    identity: PreviewIdentity,
    service: State<'_, Arc<PreviewService>>,
    webviews: State<'_, PreviewWebviews>,
) -> Result<PreviewSessionOutcome, IpcError> {
    let repository_path = match service.recorded_repository_path(identity.clone()) {
        Ok(path) => path,
        Err(shared_errors::Error::RepositoryNotInSession { .. }) => {
            return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Repository));
        }
        Err(error) => return Err(IpcError::from(error)),
    };
    if let Err(error) =
        repository_scope().require_granted_repository_path(Path::new(&repository_path))
    {
        let error = IpcError::from(error);
        if error.code.is_repository_loss() {
            return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Repository));
        }
        return Err(error);
    }
    if let Err(error) =
        run_repository_operation(repository_path, GitOperationKind::Read, || Ok(())).await
    {
        if error.code.is_repository_loss() {
            return Ok(PreviewSessionOutcome::Unavailable(PreviewUnavailable::Repository));
        }
        return Err(error);
    }
    let outcome = service.session(identity.clone());
    let live_generation = match &outcome {
        Ok(PreviewSessionOutcome::Session(session))
            if matches!(session.phase, PreviewPhase::Running | PreviewPhase::Ready)
                && session.connection == PreviewConnection::Connected
                && session.endpoint.is_some() =>
        {
            Some(session.generation)
        }
        _ => None,
    };
    close_other_revisions(&webviews, &identity, live_generation, &service)?;
    outcome.map_err(IpcError::from)
}

#[tauri::command]
#[specta::specta]
pub async fn stop_preview(
    identity: PreviewIdentity,
    generation: u64,
    service: State<'_, Arc<PreviewService>>,
    webviews: State<'_, PreviewWebviews>,
) -> Result<PreviewSessionOutcome, IpcError> {
    let repository_path = service.recorded_repository_path(identity.clone())?;
    repository_scope().require_granted_repository_path(Path::new(&repository_path))?;
    let outcome = service.stop(identity.clone(), generation).map_err(IpcError::from)?;
    close_other_revisions(&webviews, &identity, None, &service)?;
    Ok(outcome)
}
