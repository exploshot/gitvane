use std::collections::BTreeMap;
use std::path::PathBuf;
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
    PreviewConnection, PreviewIdentity, PreviewIdentityOutcome, PreviewLocalAuthorization,
    PreviewPhase, PreviewProposalLayer, PreviewRouteAvailability, PreviewSession,
    PreviewSessionOutcome, PreviewSettingsOutcome, PreviewStartOutcome, PreviewUnavailable,
    StartPreviewRequest, validate_preview_route,
};
use shared_types::repository_configuration::ResolutionContext;
use specta::Type;
use tauri::webview::{NewWindowResponse, WebviewBuilder};
use tauri::{Manager, State, WebviewUrl};
use workspace_runtime::preview::PreviewService;

use crate::error::{IpcError, IpcErrorCode};
use crate::ipc::dispatch::{GitOperationKind, run_repository_operation};

pub const PREVIEW_WEBVIEW_LABEL_PREFIX: &str = "preview-session-";
const PREVIEW_WEBVIEW_DIRECTORY: &str = "preview-webviews";
const MAX_SESSION_ID_BYTES: usize = 2048;
const LABEL_RANDOM_BYTES: usize = 16;
const ZERO_BOUND: f64 = 0.0;
const MAIN_WINDOW_LABEL: &str = "main";
const PREVIEW_WEBVIEW_REFUSED: &str = "preview webview session is unavailable";
const PREVIEW_WEBVIEW_FAILED: &str = "preview webview operation failed";
const PREVIEW_INVALID_REQUEST: &str = "invalid preview request";
const PREVIEW_BLANK_URL: &str = "about:blank";
const PREVIEW_HISTORY_BACK: &str = "history.back()";
const PREVIEW_HISTORY_FORWARD: &str = "history.forward()";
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
    owner: PreviewWebviewOwner,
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
) -> Result<bool, IpcError> {
    let Some((registered_label, entry)) = state.open.take_current(key, label) else {
        if label.is_none() {
            state.pending.remove(key);
        }
        return Ok(false);
    };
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
        close_registered(&mut state, &key, None)?;
    }
    Ok(())
}

fn label() -> Result<String, IpcError> {
    let mut random = [0_u8; LABEL_RANDOM_BYTES];
    getrandom::fill(&mut random).map_err(|_| failed())?;
    let mut label = PREVIEW_WEBVIEW_LABEL_PREFIX.to_owned();
    for byte in random {
        label.push_str(&format!("{byte:02x}"));
    }
    Ok(label)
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
        close_registered(&mut state, &key, None)?;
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
    state.pending.insert(key, (owner, bounds));
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub async fn open_preview_webview(
    session_id: String,
    owner: u64,
    app: tauri::AppHandle,
    service: State<'_, Arc<PreviewService>>,
    webviews: State<'_, PreviewWebviews>,
) -> Result<(), IpcError> {
    let key = preview_session_key(&session_id)?;
    let endpoint = live_endpoint(&key, &service)?;
    let expected_endpoint = endpoint.clone();
    let window = main_window(&app)?;
    let (webview, bootstrap, registration) = {
        let mut state = webviews.inner.lock().map_err(|_| failed())?;
        if state.pending.get(&key).is_none_or(|(current, _)| *current != owner) {
            return Err(refused());
        }
        if let Some(entry) = state.open.get_mut(&key) {
            if !entry.owner.claim(owner) {
                return Err(refused());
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
        let label = label()?;
        let data_directory = app
            .path()
            .app_local_data_dir()
            .map_err(|_| failed())?
            .join(PREVIEW_WEBVIEW_DIRECTORY)
            .join(&label);
        let navigation_origin = endpoint.clone();
        let blank = PREVIEW_BLANK_URL.parse::<tauri::Url>().map_err(|_| failed())?;
        std::fs::create_dir_all(&data_directory).map_err(|_| failed())?;
        let builder = WebviewBuilder::new(label.clone(), WebviewUrl::External(blank))
            .data_directory(data_directory.clone())
            .incognito(true)
            .on_navigation(move |url| {
                url.as_str() == PREVIEW_BLANK_URL
                    || preview_navigation_allowed(&navigation_origin, url)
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
                owner: PreviewWebviewOwner::new(owner),
            },
        );
        (webview, bootstrap, label)
    };
    let (sender, receiver) = tokio::sync::oneshot::channel();
    if webview
        .with_webview(move |platform| {
            #[cfg(target_os = "linux")]
            let installation = {
                register_preview_permission_handler(&WebkitPreviewPermissionPlatform(platform));
                Ok(())
            };
            #[cfg(not(target_os = "linux"))]
            let installation = install_preview_permission_handler(platform);
            let _send_result = sender.send(installation);
        })
        .is_err()
    {
        let mut state = webviews.inner.lock().map_err(|_| failed())?;
        close_registered(&mut state, &key, Some(&registration))?;
        return Err(failed());
    }
    let mut state = match await_preview_installation(receiver, &webviews.inner, |state| {
        preview_installation_is_current(&state.open, &key, &registration)
    })
    .await
    {
        Ok(state) => state,
        Err(error) => {
            let mut state = webviews.inner.lock().map_err(|_| failed())?;
            close_registered(&mut state, &key, Some(&registration))?;
            return Err(error);
        }
    };
    if !matches!(live_endpoint(&key, &service), Ok(current) if current == expected_endpoint) {
        close_registered(&mut state, &key, Some(&registration))?;
        return Err(refused());
    }
    if webview.navigate(bootstrap).is_err() {
        close_registered(&mut state, &key, Some(&registration))?;
        return Err(failed());
    }
    if !matches!(live_endpoint(&key, &service), Ok(current) if current == expected_endpoint) {
        close_registered(&mut state, &key, Some(&registration))?;
        return Err(refused());
    }
    Ok(())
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
            close_registered(&mut state, &key, None)?;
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
        PreviewNavigation::Reload => entry.webview.reload(),
        PreviewNavigation::Route { .. } => return Err(refused()),
    }
    .map_err(|_| failed())?;
    Ok(PreviewRouteAvailability::Unknown)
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
    if close_registered(&mut state, &key, None)? { live.map(|_| ()) } else { Err(refused()) }
}

#[tauri::command]
#[specta::specta]
pub async fn save_preview_proposal(
    identity: PreviewIdentity,
    layers: Vec<PreviewProposalLayer>,
    context: ResolutionContext,
    service: State<'_, Arc<PreviewService>>,
) -> Result<(), IpcError> {
    service.save_proposals(identity, layers, context).map_err(IpcError::from)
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
pub async fn get_preview_configuration(
    identity: PreviewIdentity,
    service: State<'_, Arc<PreviewService>>,
) -> Result<PreviewSettingsOutcome, IpcError> {
    match service.settings(identity) {
        Ok(Some(settings)) => Ok(PreviewSettingsOutcome::Settings(Box::new(settings))),
        Ok(None) => Ok(PreviewSettingsOutcome::Unavailable(PreviewUnavailable::Configuration)),
        Err(_) => Ok(PreviewSettingsOutcome::Unavailable(PreviewUnavailable::Storage)),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn resolve_preview_identity(
    repository_path: String,
    pull_request_id: String,
    revision: String,
    service: State<'_, Arc<PreviewService>>,
) -> Result<PreviewIdentityOutcome, IpcError> {
    let path = repository_path.clone();
    let common = run_repository_operation(repository_path, GitOperationKind::Read, move || {
        git_engine::repository_identity(&path)
    })
    .await;
    match preview_repository_admission(common)? {
        Some(common) => Ok(service.resolve_identity(&common, &pull_request_id, &revision).await),
        None => Ok(PreviewIdentityOutcome::Unavailable(PreviewUnavailable::Repository)),
    }
}

#[tauri::command]
#[specta::specta]
pub async fn start_preview(
    request: StartPreviewRequest,
    service: State<'_, Arc<PreviewService>>,
) -> Result<PreviewStartOutcome, IpcError> {
    validate_preview_start_request(&request)?;
    if preview_repository_admission(
        run_repository_operation(
            request.repository_path.clone(),
            GitOperationKind::Read,
            || Ok(()),
        )
        .await,
    )?
    .is_none()
    {
        return Ok(PreviewStartOutcome::Unavailable(PreviewUnavailable::Repository));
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
    close_other_revisions(&webviews, &identity, live_generation)?;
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
    let outcome = service.stop(identity.clone(), generation).map_err(IpcError::from)?;
    close_other_revisions(&webviews, &identity, None)?;
    Ok(outcome)
}
