use block2::{DynBlock, RcBlock};
use gpui::{
    Bounds, Pixels, PlatformWebView, WebViewEvent, WebViewEventSender, WebViewFocusSender,
    WebViewMessage, WebViewNavigation, WebViewScript, WebViewUnavailable, is_loopback_url,
    is_remote_url,
};
use objc2::{
    ClassType, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
    sel,
};
use objc2_app_kit::{NSApplication, NSEvent, NSEventModifierFlags, NSView, NSWindow};
use objc2_foundation::{
    NSArray, NSError, NSInteger, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSet, NSSize,
    NSString, NSURL, NSURLRequest,
};
use objc2_web_kit::{
    WKContentRuleList, WKContentRuleListStore, WKFrameInfo, WKMediaCaptureType, WKNavigation,
    WKNavigationAction, WKNavigationActionPolicy, WKNavigationDelegate, WKNavigationResponse,
    WKNavigationResponsePolicy, WKNavigationType, WKPermissionDecision, WKPreferences,
    WKScriptMessage, WKScriptMessageHandler, WKSecurityOrigin, WKUIDelegate,
    WKUserContentController, WKUserScript, WKUserScriptInjectionTime, WKWebView,
    WKWebViewConfiguration, WKWebsiteDataStore,
};
use std::{
    cell::RefCell,
    ptr::NonNull,
    rc::{Rc, Weak},
};

const RULE_LIST_IDENTIFIER: &str = "gpui-web-view-loopback";
const NAVIGATION_CANCELLED: NSInteger = -999;
const FRAME_LOAD_INTERRUPTED: NSInteger = 102;
const SUPERSEDED_ERROR_CODES: [NSInteger; 2] = [NAVIGATION_CANCELLED, FRAME_LOAD_INTERRUPTED];
const EMPTY_FRAME_URLS: [&str; 2] = ["about:blank", "about:srcdoc"];
const LOOPBACK_HOST: &str = "127.0.0.1";
const WEB_TRANSPORT_FEATURE: &str = "WebTransportEnabled";
const DNS_PREFETCH_FEATURE: &str = "LinkDNSPrefetchEnabled";

fn loopback_rules(port: u16) -> String {
    format!(
        r#"[
{{"trigger":{{"url-filter":".*"}},"action":{{"type":"block"}}}},
{{"trigger":{{"url-filter":"^http://127\\.0\\.0\\.1:{port}/"}},"action":{{"type":"ignore-previous-rules"}}}},
{{"trigger":{{"url-filter":"^ws://127\\.0\\.0\\.1:{port}/"}},"action":{{"type":"ignore-previous-rules"}}}},
{{"trigger":{{"url-filter":"^blob:http://127\\.0\\.0\\.1:{port}/"}},"action":{{"type":"ignore-previous-rules"}}}},
{{"trigger":{{"url-filter":"^data:"}},"action":{{"type":"ignore-previous-rules"}}}},
{{"trigger":{{"url-filter":"^about:"}},"action":{{"type":"ignore-previous-rules"}}}}
]"#
    )
}

struct WebViewGuardIvars {
    port: u16,
    message_limit: usize,
    events: WebViewEventSender,
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements and `WebViewGuard` does not implement
    // `Drop`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = WebViewGuardIvars]
    struct WebViewGuard;

    unsafe impl NSObjectProtocol for WebViewGuard {}

    unsafe impl WKNavigationDelegate for WebViewGuard {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide_navigation(
            &self,
            _web_view: &WKWebView,
            action: &WKNavigationAction,
            decide: &DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            decide.call((if self.permits(action) {
                WKNavigationActionPolicy::Allow
            } else {
                match followed_link(action) {
                    Some(url) => self.ivars().events.follow(url),
                    None => self.report(WebViewEvent::Refused),
                }
                WKNavigationActionPolicy::Cancel
            },));
        }

        #[unsafe(method(webView:decidePolicyForNavigationResponse:decisionHandler:))]
        fn decide_response(
            &self,
            _web_view: &WKWebView,
            response: &WKNavigationResponse,
            decide: &DynBlock<dyn Fn(WKNavigationResponsePolicy)>,
        ) {
            decide.call((if unsafe { response.canShowMIMEType() } {
                WKNavigationResponsePolicy::Allow
            } else {
                self.report(WebViewEvent::Refused);
                WKNavigationResponsePolicy::Cancel
            },));
        }

        #[unsafe(method(webView:didStartProvisionalNavigation:))]
        fn started(&self, _web_view: &WKWebView, _navigation: Option<&WKNavigation>) {
            self.report(WebViewEvent::Started);
        }

        // The web process sends the messages of a document after this call, on the same connection.
        #[unsafe(method(webView:didCommitNavigation:))]
        fn committed(&self, _web_view: &WKWebView, _navigation: Option<&WKNavigation>) {
            self.ivars().events.begin_document();
        }

        #[unsafe(method(webView:didFinishNavigation:))]
        fn finished(&self, _web_view: &WKWebView, _navigation: Option<&WKNavigation>) {
            self.report(WebViewEvent::Finished);
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn failed_to_start(
            &self,
            _web_view: &WKWebView,
            _navigation: Option<&WKNavigation>,
            error: &NSError,
        ) {
            self.report_failure(error);
        }

        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn failed(
            &self,
            _web_view: &WKWebView,
            _navigation: Option<&WKNavigation>,
            error: &NSError,
        ) {
            self.report_failure(error);
        }

        #[unsafe(method(webViewWebContentProcessDidTerminate:))]
        fn terminated(&self, _web_view: &WKWebView) {
            self.report(WebViewEvent::Crashed);
        }
    }

    unsafe impl WKUIDelegate for WebViewGuard {
        #[unsafe(method(webView:requestMediaCapturePermissionForOrigin:initiatedByFrame:type:decisionHandler:))]
        fn refuse_media_capture(
            &self,
            _web_view: &WKWebView,
            _origin: &WKSecurityOrigin,
            _frame: &WKFrameInfo,
            _kind: WKMediaCaptureType,
            decide: &DynBlock<dyn Fn(WKPermissionDecision)>,
        ) {
            decide.call((WKPermissionDecision::Deny,));
        }
    }

    unsafe impl WKScriptMessageHandler for WebViewGuard {
        #[unsafe(method(userContentController:didReceiveScriptMessage:))]
        fn receive(&self, _controller: &WKUserContentController, message: &WKScriptMessage) {
            // SAFETY: These are plain property reads of a live message.
            let (main_frame, body) = unsafe { (message.frameInfo().isMainFrame(), message.body()) };
            if !main_frame {
                return;
            }
            let text = body
                .downcast_ref::<NSString>()
                .filter(|text| text.length() <= self.ivars().message_limit);
            self.ivars().events.post(match text {
                Some(text) => WebViewMessage::Text(text.to_string()),
                None => WebViewMessage::Refused,
            });
        }
    }
);

impl WebViewGuard {
    fn new(ivars: WebViewGuardIvars, marker: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(marker).set_ivars(ivars);
        // SAFETY: `NSObject`'s `init` is its designated initializer.
        unsafe { msg_send![super(this), init] }
    }

    fn report(&self, event: WebViewEvent) {
        self.ivars().events.send(event);
    }

    // A navigation that was replaced, or that this guard refused, also arrives as a failure.
    fn report_failure(&self, error: &NSError) {
        if !SUPERSEDED_ERROR_CODES.contains(&error.code()) {
            self.report(WebViewEvent::Failed);
        }
    }

    // A navigation without a target frame asks for a new window.
    fn permits(&self, action: &WKNavigationAction) -> bool {
        // SAFETY: These are plain property reads of a live navigation action.
        let (download, target, request) = unsafe {
            (
                action.shouldPerformDownload(),
                action.targetFrame(),
                action.request(),
            )
        };
        let (false, Some(target)) = (download, target) else {
            return false;
        };
        let Some(url) = request.URL().and_then(|url| url.absoluteString()) else {
            return false;
        };
        let url = url.to_string();
        is_loopback_url(self.ivars().port, &url)
            || (EMPTY_FRAME_URLS.contains(&url.as_str()) && !unsafe { target.isMainFrame() })
    }
}

// see NGG-4150: a host script must not count as the person's click
fn runs_without_gesture() -> bool {
    WKWebView::class().responds_to(sel!(
        _evaluateJavaScriptWithoutUserGesture:completionHandler:
    ))
}

// see NGG-4150: private property, a WebKit without it opens nothing
fn followed_link(action: &WKNavigationAction) -> Option<String> {
    if !runs_without_gesture() || !action.respondsToSelector(sel!(_isUserInitiated)) {
        return None;
    }
    // SAFETY: These are plain property reads of a live navigation action, and
    // `_isUserInitiated` is a boolean.
    let (kind, initiated, request) = unsafe {
        let initiated: bool = msg_send![action, _isUserInitiated];
        (action.navigationType(), initiated, action.request())
    };
    if kind != WKNavigationType::LinkActivated || !initiated {
        return None;
    }
    let url = request.URL()?.absoluteString()?.to_string();
    is_remote_url(&url).then_some(url)
}

define_class!(
    // SAFETY: `WKWebView` permits subclassing and `PageView` does not implement `Drop`.
    #[unsafe(super(WKWebView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = WebViewFocusSender]
    struct PageView;

    impl PageView {
        #[unsafe(method(becomeFirstResponder))]
        fn become_first_responder(&self) -> bool {
            // SAFETY: The superclass implements this `NSResponder` method.
            let accepted: bool = unsafe { msg_send![super(self), becomeFirstResponder] };
            if accepted {
                self.ivars().unbounded_send(()).ok();
            }
            accepted
        }
    }
);

impl PageView {
    fn new(
        configuration: &WKWebViewConfiguration,
        focused: WebViewFocusSender,
        marker: MainThreadMarker,
    ) -> Retained<Self> {
        let this = Self::alloc(marker).set_ivars(focused);
        // SAFETY: `initWithFrame:configuration:` is the designated initializer of `WKWebView`.
        unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO, configuration: configuration] }
    }
}

define_class!(
    // SAFETY: `NSView` permits subclassing and `WebViewHost` does not implement `Drop`. The
    // overridden methods keep events the page left unhandled away from the GPUI view behind it.
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    struct WebViewHost;

    impl WebViewHost {
        #[unsafe(method(keyDown:))]
        fn key_down(&self, _event: &NSEvent) {}

        #[unsafe(method(keyUp:))]
        fn key_up(&self, _event: &NSEvent) {}

        #[unsafe(method(scrollWheel:))]
        fn scroll_wheel(&self, _event: &NSEvent) {}
    }
);

impl WebViewHost {
    fn new(marker: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(marker).set_ivars(());
        // SAFETY: `initWithFrame:` is the designated initializer of `NSView`.
        unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] }
    }

    fn focused_window(&self) -> Option<Retained<NSWindow>> {
        let window = self.window()?;
        let focused = window.firstResponder()?.downcast::<NSView>().ok()?;
        focused.isDescendantOf(self).then_some(window)
    }
}

enum PageState {
    Preparing(Option<Retained<NSURL>>),
    Restricted,
    Refused,
}

struct Page {
    view: Retained<PageView>,
    state: RefCell<PageState>,
    guard: Retained<WebViewGuard>,
}

impl Page {
    fn load(&self, url: &NSURL) {
        // SAFETY: The web view lives on the main thread, as does `self`.
        unsafe { self.view.loadRequest(&NSURLRequest::requestWithURL(url)) };
    }

    fn restrict(&self, rules: Option<&WKContentRuleList>) {
        let Some(rules) = rules else {
            self.state.replace(PageState::Refused);
            self.guard
                .report(WebViewEvent::Unavailable(WebViewUnavailable::Policy));
            return;
        };
        // SAFETY: The configuration's controller is shared with the web view it created.
        unsafe {
            self.view
                .configuration()
                .userContentController()
                .addContentRuleList(rules);
        }
        if let PageState::Preparing(Some(url)) = self.state.replace(PageState::Restricted) {
            self.load(&url);
        }
    }
}

struct MacWebView {
    page: Rc<Page>,
    host: Retained<WebViewHost>,
}

impl PlatformWebView for MacWebView {
    fn load(&self, url: &str) {
        let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) else {
            self.page.guard.report(WebViewEvent::Refused);
            return;
        };
        if let PageState::Preparing(queued) = &mut *self.page.state.borrow_mut() {
            *queued = Some(url);
            return;
        }
        if matches!(&*self.page.state.borrow(), PageState::Restricted) {
            self.page.load(&url);
        }
    }

    fn url(&self) -> Option<String> {
        // SAFETY: A property read of a web view on the main thread.
        let url = unsafe { self.page.view.URL() }?;
        url.absoluteString().map(|url| url.to_string())
    }

    fn navigate(&self, navigation: WebViewNavigation) {
        let view = &self.page.view;
        // SAFETY: History navigation passes the navigation delegate like any other.
        unsafe {
            match navigation {
                WebViewNavigation::Back => view.goBack(),
                WebViewNavigation::Forward => view.goForward(),
                WebViewNavigation::Reload => view.reload(),
            }
        };
    }

    fn run_script(&self, source: &str) {
        let script = NSString::from_str(source);
        let view = &self.page.view;
        // SAFETY: The script runs in the web process, and a missing handler drops its result.
        // The private selector takes the arguments of its public counterpart.
        unsafe {
            if runs_without_gesture() {
                let dropped: Option<&DynBlock<dyn Fn(*mut AnyObject, *mut NSError)>> = None;
                let _: () = msg_send![
                    view,
                    _evaluateJavaScriptWithoutUserGesture: &*script,
                    completionHandler: dropped
                ];
            } else {
                view.evaluateJavaScript_completionHandler(&script, None);
            }
        }
    }

    fn place(&self, bounds: Bounds<Pixels>, visible: Bounds<Pixels>) {
        // SAFETY: The superview is the live GPUI view the host was added to.
        let Some(parent) = (unsafe { self.host.superview() }) else {
            return;
        };
        let length = |pixels: Pixels| f64::from(f32::from(pixels));
        let window_height = parent.bounds().size.height;
        let host_frame = NSRect::new(
            NSPoint::new(
                length(visible.origin.x),
                window_height - length(visible.bottom()),
            ),
            NSSize::new(length(visible.size.width), length(visible.size.height)),
        );
        let page_frame = NSRect::new(
            NSPoint::new(
                length(bounds.origin.x - visible.origin.x),
                length(visible.bottom() - bounds.bottom()),
            ),
            NSSize::new(length(bounds.size.width), length(bounds.size.height)),
        );
        if self.host.frame() != host_frame {
            self.host.setFrame(host_frame);
        }
        if self.page.view.frame() != page_frame {
            self.page.view.setFrame(page_frame);
        }
        if self.host.isHidden() {
            self.host.setHidden(false);
        }
    }

    fn hide(&self) {
        if !self.host.isHidden() {
            self.release_focus();
            self.host.setHidden(true);
        }
    }

    fn release_focus(&self) {
        if let Some(window) = self.host.focused_window() {
            // SAFETY: The superview is the live GPUI view the host was added to.
            let parent = unsafe { self.host.superview() };
            window.makeFirstResponder(parent.as_deref().map(|view| &**view));
        }
    }
}

impl Drop for MacWebView {
    fn drop(&mut self) {
        self.release_focus();
        // SAFETY: Stopping a load is valid at any time on the main thread.
        unsafe { self.page.view.stopLoading() };
        self.host.removeFromSuperview();
    }
}

pub(crate) fn open_web_view(
    native_view: NonNull<AnyObject>,
    port: u16,
    script: Option<&WebViewScript>,
    events: WebViewEventSender,
    focused: WebViewFocusSender,
) -> Result<Box<dyn PlatformWebView>, WebViewUnavailable> {
    let marker = MainThreadMarker::new().ok_or(WebViewUnavailable::Platform)?;
    // SAFETY: `native_view` is the live GPUIView, an `NSView` subclass, of an open window.
    let parent = unsafe { native_view.cast::<NSView>().as_ref() };
    let message_limit = script.map_or(0, |script| script.message_limit);
    let ivars = WebViewGuardIvars {
        port,
        message_limit,
        events,
    };
    let guard = WebViewGuard::new(ivars, marker);
    let host = WebViewHost::new(marker);
    // SAFETY: The configuration is complete before the web view copies it, and the delegates are
    // held by `Page` for as long as the web view, which only keeps weak references to them.
    let view = unsafe {
        let configuration = WKWebViewConfiguration::new(marker);
        configuration.setWebsiteDataStore(&WKWebsiteDataStore::nonPersistentDataStore(marker));
        configuration
            .preferences()
            .setJavaScriptCanOpenWindowsAutomatically(false);
        configuration.setAllowsAirPlayForMediaPlayback(false);
        restrict_network(&configuration)?;
        if let Some(script) = script {
            let controller = configuration.userContentController();
            let channel = NSString::from_str(&script.channel);
            controller.addScriptMessageHandler_name(ProtocolObject::from_ref(&*guard), &channel);
            controller.addUserScript(
                &WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                    WKUserScript::alloc(marker),
                    &NSString::from_str(&script.source),
                    WKUserScriptInjectionTime::AtDocumentStart,
                    true,
                ),
            );
        }
        let view = PageView::new(&configuration, focused, marker);
        view.setNavigationDelegate(Some(ProtocolObject::from_ref(&*guard)));
        view.setUIDelegate(Some(ProtocolObject::from_ref(&*guard)));
        view.setAllowsLinkPreview(false);
        view
    };
    view.unregisterDraggedTypes();
    host.setHidden(true);
    host.setClipsToBounds(true);
    host.addSubview(&view);
    parent.addSubview(&host);
    let web_view = MacWebView {
        page: Rc::new(Page {
            view,
            state: RefCell::new(PageState::Preparing(None)),
            guard,
        }),
        host,
    };
    compile_rules(port, &web_view.page, marker)?;
    Ok(Box::new(web_view))
}

/// Closes the network paths that content rules do not cover: WebRTC, WebTransport and hosts other
/// than the loopback address. WebKit only has private settings for them, so a WebKit that lacks one
/// of these settings shows no page.
fn restrict_network(configuration: &WKWebViewConfiguration) -> Result<(), WebViewUnavailable> {
    // SAFETY: The configuration belongs to no web view yet.
    let preferences = unsafe { configuration.preferences() };
    let supported = configuration.respondsToSelector(sel!(_setAllowedNetworkHosts:))
        && preferences.respondsToSelector(sel!(_setPeerConnectionEnabled:))
        && preferences.respondsToSelector(sel!(_setEnabled:forFeature:))
        && WKPreferences::class()
            .class_method(sel!(_features))
            .is_some();
    if !supported {
        return Err(WebViewUnavailable::Outdated);
    }
    // SAFETY: `_features` is a class property that returns an array of `_WKFeature` objects.
    let features: Option<Retained<NSArray<NSObject>>> =
        unsafe { msg_send![WKPreferences::class(), _features] };
    let features = features.ok_or(WebViewUnavailable::Outdated)?;
    let feature = |key: &str| features.iter().find(|feature| has_key(feature, key));
    let web_transport = feature(WEB_TRANSPORT_FEATURE).ok_or(WebViewUnavailable::Outdated)?;
    // Only some WebKit releases have this one. The others prefetch nothing or ask the content rules.
    let dns_prefetch = feature(DNS_PREFETCH_FEATURE);
    let hosts = NSSet::from_retained_slice(&[NSString::from_str(LOOPBACK_HOST)]);
    // SAFETY: The receivers respond to these selectors, whose arguments are a set of strings, a
    // boolean, and a boolean with a feature from `_features`.
    unsafe {
        let _: () = msg_send![configuration, _setAllowedNetworkHosts: &*hosts];
        let _: () = msg_send![&*preferences, _setPeerConnectionEnabled: false];
        for feature in std::iter::once(web_transport).chain(dns_prefetch) {
            let _: () = msg_send![&*preferences, _setEnabled: false, forFeature: &*feature];
        }
    }
    Ok(())
}

fn has_key(feature: &NSObject, wanted: &str) -> bool {
    if !feature.respondsToSelector(sel!(key)) {
        return false;
    }
    // SAFETY: `key` is a string property of `_WKFeature`.
    let key: Option<Retained<NSString>> = unsafe { msg_send![feature, key] };
    key.is_some_and(|key| key.to_string() == wanted)
}

fn compile_rules(
    port: u16,
    page: &Rc<Page>,
    marker: MainThreadMarker,
) -> Result<(), WebViewUnavailable> {
    let page: Weak<Page> = Rc::downgrade(page);
    let compiled = RcBlock::new(move |rules: *mut WKContentRuleList, _: *mut NSError| {
        if let Some(page) = page.upgrade() {
            // SAFETY: WebKit passes null or a rule list that is live for this call.
            page.restrict(unsafe { rules.as_ref() });
        }
    });
    // SAFETY: WebKit copies the block and calls it once, on the main thread.
    unsafe {
        WKContentRuleListStore::defaultStore(marker)
            .ok_or(WebViewUnavailable::Policy)?
            .compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
                Some(&NSString::from_str(RULE_LIST_IDENTIFIER)),
                Some(&NSString::from_str(&loopback_rules(port))),
                Some(&compiled),
            );
    }
    Ok(())
}

/// Sends an editing shortcut to the page that has the keyboard focus. Such a page gets no other
/// chance: AppKit offers key equivalents to the GPUI view first.
pub(crate) fn perform_edit_shortcut(native_view: &AnyObject, event: NonNull<AnyObject>) -> bool {
    let Some(marker) = MainThreadMarker::new() else {
        return false;
    };
    let focused = native_view.downcast_ref::<NSView>().is_some_and(|view| {
        view.subviews().iter().any(|child| {
            child
                .downcast_ref::<WebViewHost>()
                .is_some_and(|host| host.focused_window().is_some())
        })
    });
    if !focused {
        return false;
    }
    // SAFETY: AppKit passes a live `NSEvent` to `performKeyEquivalent:`.
    let event = unsafe { event.cast::<NSEvent>().as_ref() };
    let flags = event.modifierFlags();
    let other = NSEventModifierFlags::Control | NSEventModifierFlags::Option;
    if !flags.contains(NSEventModifierFlags::Command) || flags.intersects(other) {
        return false;
    }
    let Some(key) = event.charactersIgnoringModifiers() else {
        return false;
    };
    let shift = flags.contains(NSEventModifierFlags::Shift);
    let action = match (key.to_string().to_lowercase().as_str(), shift) {
        ("c", false) => sel!(copy:),
        ("x", false) => sel!(cut:),
        ("v", false) => sel!(paste:),
        ("a", false) => sel!(selectAll:),
        ("z", false) => sel!(undo:),
        ("z", true) => sel!(redo:),
        _ => return false,
    };
    // SAFETY: These are the standard editing actions, sent along the responder chain.
    unsafe { NSApplication::sharedApplication(marker).sendAction_to_from(action, None, None) }
}
