use crate::{
    App, Bounds, Corners, CursorStyle, Element, ElementId, FocusHandle, Global, GlobalElementId,
    Hitbox, HitboxBehavior, InspectorElementId, IntoElement, LayoutId, MouseDownEvent, Pixels,
    RenderImage, Style, StyleRefinement, Styled, Window,
};
use futures::{StreamExt, channel::mpsc};
use refineable::Refineable;
use std::{cell::RefCell, rc::Rc, sync::Arc};

const LOOPBACK_PREFIX: &str = "http://127.0.0.1:";
const URL_PORT_ENDS: [char; 3] = ['/', '?', '#'];
const WEB_VIEW_ID: &str = "web-view";
const REMOTE_SCHEMES: [&str; 2] = ["https://", "http://"];
const LOCAL_HOSTS: [&str; 4] = ["localhost", "0.0.0.0", "[::1]", "[::]"];
const LOCAL_HOST_PREFIX: &str = "127.";
const LOCAL_HOST_SUFFIX: &str = ".localhost";
const LOCAL_MAPPED_PREFIXES: [&str; 3] = ["[::ffff:7f", "[::ffff:127.", "[::ffff:0"];

/// Why a platform cannot show web content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebViewUnavailable {
    /// The platform has no web view.
    Platform,
    /// The system is too old to restrict the network access of a page, so nothing was loaded.
    Outdated,
    /// The network restriction could not be installed, so nothing was loaded.
    Policy,
    /// This build of the platform has no web view of its own to show pages with.
    Missing,
    /// A web view process exists but could not be isolated, so nothing was loaded.
    Sandbox,
}

/// A script that runs in the page, and the one channel through which the page can answer it.
#[derive(Clone, Debug)]
pub struct WebViewScript {
    /// JavaScript that runs at the start of every document of the main frame. It shares the
    /// JavaScript world of the page, so the page can change it and can forge its messages.
    pub source: String,
    /// Name of the message handler, reached as `window.webkit.messageHandlers.<channel>`.
    pub channel: String,
    /// Longest message the channel accepts, in UTF-16 code units.
    pub message_limit: usize,
}

/// Something the page posted. Untrusted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebViewMessage {
    /// A string within the limit.
    Text(String),
    /// Anything else. Its content is dropped.
    Refused,
}

/// The document in the main frame and what it posted last.
#[derive(Debug, Default)]
pub struct WebViewDocument {
    /// Counts the documents the view has shown.
    pub number: u64,
    /// The newest message of this document, unless it was taken before.
    pub message: Option<WebViewMessage>,
}

/// What happened inside a web view. Never carries page content: see [`WebViewDocument`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebViewEvent {
    /// A navigation started.
    Started,
    /// The main frame shows another document, or its document posted a message. See
    /// [`WebViewEvents::take_document`].
    Document,
    /// The page finished loading.
    Finished,
    /// The page failed to load.
    Failed,
    /// A navigation, new window or download outside the policy was refused.
    Refused,
    /// The page left its origin and the view has ended. Only a new view shows it again.
    Left,
    /// The person followed a link to another site. See [`WebViewEvents::take_link`].
    Link,
    /// The process that renders the page ended.
    Crashed,
    /// The web view cannot be shown.
    Unavailable(WebViewUnavailable),
}

/// A step the host takes in the page's own history.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebViewNavigation {
    /// Go to the previous page.
    Back,
    /// Go to the next page.
    Forward,
    /// Load the current page again.
    Reload,
}

#[derive(Default)]
struct WebViewMailbox {
    document: WebViewDocument,
    announced: bool,
    link: Option<String>,
    failure: Option<String>,
}

/// Reports events from the platform to the owner of a [`WebViewHandle`]. Only the newest message
/// waits for the owner, so a page cannot fill the memory of the app.
#[derive(Clone)]
pub struct WebViewEventSender {
    events: mpsc::UnboundedSender<WebViewEvent>,
    mailbox: Rc<RefCell<WebViewMailbox>>,
}

impl WebViewEventSender {
    /// Reports `event`.
    pub fn send(&self, event: WebViewEvent) {
        self.events.unbounded_send(event).ok();
    }

    /// Reports that the main frame shows another document. Drops the message of the previous one.
    pub fn begin_document(&self) {
        self.change(|document| {
            document.number += 1;
            document.message = None;
        });
    }

    /// Reports a message of the current document.
    pub fn post(&self, message: WebViewMessage) {
        self.change(|document| document.message = Some(message));
    }

    /// Reports a link to another site. Only the newest one waits.
    pub fn follow(&self, url: String) {
        if self.mailbox.borrow_mut().link.replace(url).is_none() {
            self.send(WebViewEvent::Link);
        }
    }

    /// Keeps why the view failed, for the event that follows.
    pub fn fail(&self, failure: String) {
        self.mailbox.borrow_mut().failure = Some(failure);
    }

    fn change(&self, change: impl FnOnce(&mut WebViewDocument)) {
        let mut mailbox = self.mailbox.borrow_mut();
        change(&mut mailbox.document);
        if !mailbox.announced {
            mailbox.announced = true;
            self.send(WebViewEvent::Document);
        }
    }
}

/// Reports that the page took the keyboard focus from the window.
pub type WebViewFocusSender = mpsc::UnboundedSender<()>;

/// Receives the events of a [`WebViewHandle`].
pub struct WebViewEvents {
    events: mpsc::UnboundedReceiver<WebViewEvent>,
    mailbox: Rc<RefCell<WebViewMailbox>>,
}

impl WebViewEvents {
    /// Waits for the next event. `None` once the handle and its view are gone.
    pub async fn next(&mut self) -> Option<WebViewEvent> {
        self.events.next().await
    }

    /// Takes the newest link to another site. Untrusted.
    pub fn take_link(&self) -> Option<String> {
        self.mailbox.borrow_mut().link.take()
    }

    /// Takes the reason of the newest failure. Untrusted.
    pub fn take_failure(&self) -> Option<String> {
        self.mailbox.borrow_mut().failure.take()
    }

    /// Takes the newest message together with the number of the document that posted it.
    pub fn take_document(&self) -> WebViewDocument {
        let mut mailbox = self.mailbox.borrow_mut();
        mailbox.announced = false;
        WebViewDocument {
            number: mailbox.document.number,
            message: mailbox.document.message.take(),
        }
    }
}

/// A native web view restricted to one loopback port. Dropping it removes the view.
pub trait PlatformWebView {
    /// Loads a URL of the permitted origin.
    fn load(&self, url: &str);
    /// Moves through the history of the page.
    fn navigate(&self, navigation: WebViewNavigation);
    /// Runs JavaScript in the main frame. Its result is dropped.
    fn run_script(&self, source: &str);
    /// Shows the part of `bounds` that lies inside `visible`, in window coordinates, at the
    /// window's current backing `scale_factor`. A platform whose native view scales its own
    /// content (points, not device pixels) ignores `scale_factor`. `hitbox`, `window` and `cx`
    /// let a platform without a native overlay view (see [`WebViewOpener`]) register its own
    /// input and focus handling for the frame being painted; a platform with a native view
    /// ignores them, since the platform delivers input to that view directly.
    fn place(
        &self,
        bounds: Bounds<Pixels>,
        visible: Bounds<Pixels>,
        scale_factor: f32,
        hitbox: &Hitbox,
        focus: &FocusHandle,
        window: &mut Window,
        cx: &mut App,
    );
    /// Hides the view and returns its keyboard focus to the window.
    fn hide(&self);
    /// Returns the keyboard focus to the window.
    fn release_focus(&self);
    /// The cursor the page wants shown over it, for a platform that draws its own cursor instead
    /// of a native view setting the system cursor itself. `None` leaves the window's cursor alone.
    fn cursor(&self) -> Option<CursorStyle> {
        None
    }
    /// The address of the document in the main frame.
    fn url(&self) -> Option<String> {
        None
    }
    /// The newest page frame ready to paint, for a platform that draws the page through GPUI's
    /// own image path instead of a native overlay. See [`WebViewOpener`].
    fn image(&self) -> Option<Arc<RenderImage>> {
        None
    }
    /// Tells the platform its image was painted and the slot behind it may be reused.
    fn image_taken(&self) {}
}

/// Lets a platform without a native overlay view show a [`WebViewHandle`] by drawing its frames
/// through GPUI's own image path. Registered once with [`set_web_view_opener`]; a platform with a
/// native view (see [`PlatformWindow::open_web_view`]) needs none of this.
pub trait WebViewOpener: 'static {
    /// Starts showing the page restricted to `port`. Same contract as
    /// [`PlatformWindow::open_web_view`], with the window and app available for scheduling work.
    fn open(
        &self,
        window: &Window,
        cx: &App,
        port: u16,
        script: Option<&WebViewScript>,
        events: WebViewEventSender,
        focused: WebViewFocusSender,
    ) -> Result<Box<dyn PlatformWebView>, WebViewUnavailable>;
}

struct WebViewOpenerGlobal(Rc<dyn WebViewOpener>);

impl Global for WebViewOpenerGlobal {}

/// Registers `opener` so every [`WebViewHandle`] asks it before the platform window.
pub fn set_web_view_opener(cx: &mut App, opener: Rc<dyn WebViewOpener>) {
    cx.set_global(WebViewOpenerGlobal(opener));
}

/// Whether `url`, in serialized form, is a web address of another computer.
pub fn is_remote_url(url: &str) -> bool {
    let Some(rest) = REMOTE_SCHEMES
        .iter()
        .find_map(|scheme| url.strip_prefix(scheme))
    else {
        return false;
    };
    let Some(server) = rest.split(URL_PORT_ENDS).next() else {
        return false;
    };
    if server.contains('@') {
        return false;
    }
    let host = match server.split_once(']') {
        Some((address, _)) if server.starts_with('[') => Some(format!("{address}]")),
        _ => server.split(':').next().map(str::to_owned),
    };
    let Some(host) = host.map(|host| host.to_ascii_lowercase()) else {
        return false;
    };
    let host = host.trim_end_matches('.');
    !host.is_empty()
        && !LOCAL_HOSTS.contains(&host)
        && !host.starts_with(LOCAL_HOST_PREFIX)
        && !LOCAL_MAPPED_PREFIXES
            .iter()
            .any(|prefix| host.starts_with(prefix))
        && !host.ends_with(LOCAL_HOST_SUFFIX)
}

/// Whether `url`, in serialized form, belongs to the plain HTTP origin of `port` on 127.0.0.1.
pub fn is_loopback_url(port: u16, url: &str) -> bool {
    url.strip_prefix(LOOPBACK_PREFIX)
        .and_then(|rest| rest.strip_prefix(port.to_string().as_str()))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(URL_PORT_ENDS))
}

/// The path of `url` if it belongs to the origin of `port`.
pub fn loopback_route(port: u16, url: &str) -> Option<&str> {
    if !is_loopback_url(port, url) {
        return None;
    }
    let rest = url
        .strip_prefix(LOOPBACK_PREFIX)?
        .strip_prefix(port.to_string().as_str())?;
    rest.split(['?', '#'])
        .next()
        .filter(|route| route.starts_with('/'))
}

fn loopback_port(url: &str) -> Option<u16> {
    let port = url
        .strip_prefix(LOOPBACK_PREFIX)?
        .split(URL_PORT_ENDS)
        .next()?
        .parse::<u16>()
        .ok()?;
    is_loopback_url(port, url).then_some(port)
}

enum WebViewSlot {
    Unopened(String),
    Open(Box<dyn PlatformWebView>),
    Unavailable,
}

struct WebViewState {
    port: u16,
    script: Option<WebViewScript>,
    events: WebViewEventSender,
    slot: WebViewSlot,
    presence: u64,
    focus_handle: Option<FocusHandle>,
}

/// Owns one web view that may only show the origin of one loopback port.
#[derive(Clone)]
pub struct WebViewHandle(Rc<RefCell<WebViewState>>);

impl WebViewHandle {
    /// Creates a handle that shows `url` and stays on its origin. `None` unless that origin is
    /// plain HTTP on a port of 127.0.0.1. The native view opens when its element is first painted.
    pub fn new(url: &str, script: Option<WebViewScript>) -> Option<(Self, WebViewEvents)> {
        let port = loopback_port(url)?;
        let (events, receiver) = mpsc::unbounded();
        let mailbox = Rc::new(RefCell::new(WebViewMailbox::default()));
        let receiver = WebViewEvents {
            events: receiver,
            mailbox: mailbox.clone(),
        };
        let state = WebViewState {
            port,
            script,
            events: WebViewEventSender { events, mailbox },
            slot: WebViewSlot::Unopened(url.to_owned()),
            presence: 0,
            focus_handle: None,
        };
        Some((Self(Rc::new(RefCell::new(state))), receiver))
    }

    /// The focus handle this view's element registers every frame, lazily created on first use.
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        let mut state = self.0.borrow_mut();
        state
            .focus_handle
            .get_or_insert_with(|| cx.focus_handle())
            .clone()
    }

    /// Moves through the history of the page.
    pub fn navigate(&self, navigation: WebViewNavigation) {
        self.with_view(|view| view.navigate(navigation));
    }

    /// Runs JavaScript in the page. Does nothing before the native view is open.
    pub fn run_script(&self, source: &str) {
        self.with_view(|view| view.run_script(source));
    }

    /// The path of the page, without query and fragment. Chosen by the page.
    pub fn route(&self) -> Option<String> {
        let state = self.0.borrow();
        let WebViewSlot::Open(view) = &state.slot else {
            return None;
        };
        loopback_route(state.port, &view.url()?).map(str::to_owned)
    }

    /// Loads `route` on the origin of the page.
    pub fn open_route(&self, route: &str) {
        if route.starts_with('/') {
            let url = format!("{LOOPBACK_PREFIX}{}{route}", self.0.borrow().port);
            self.with_view(|view| view.load(&url));
        }
    }

    fn open(&self, window: &Window, cx: &App) {
        let mut state = self.0.borrow_mut();
        let WebViewSlot::Unopened(url) = &state.slot else {
            return;
        };
        let (focus, mut focused) = mpsc::unbounded();
        let opener = cx
            .try_global::<WebViewOpenerGlobal>()
            .map(|global| global.0.clone());
        let opened = match opener {
            Some(opener) => opener.open(
                window,
                cx,
                state.port,
                state.script.as_ref(),
                state.events.clone(),
                focus,
            ),
            None => window.platform_window.open_web_view(
                state.port,
                state.script.as_ref(),
                state.events.clone(),
                focus,
            ),
        };
        state.slot = match opened {
            Ok(view) => {
                view.load(url);
                window
                    .spawn(cx, async move |cx| {
                        while focused.next().await.is_some() {
                            if cx.update(|window, cx| window.blur(cx)).is_err() {
                                return;
                            }
                        }
                    })
                    .detach();
                WebViewSlot::Open(view)
            }
            Err(reason) => {
                state.events.send(WebViewEvent::Unavailable(reason));
                WebViewSlot::Unavailable
            }
        };
    }

    fn arrive(&self) -> WebViewPresence {
        let mut state = self.0.borrow_mut();
        state.presence += 1;
        WebViewPresence {
            handle: self.clone(),
            presence: state.presence,
        }
    }

    fn with_view(&self, run: impl FnOnce(&dyn PlatformWebView)) {
        if let WebViewSlot::Open(view) = &self.0.borrow().slot {
            run(view.as_ref());
        }
    }

    fn image(&self) -> Option<Arc<RenderImage>> {
        match &self.0.borrow().slot {
            WebViewSlot::Open(view) => view.image(),
            WebViewSlot::Unopened(_) | WebViewSlot::Unavailable => None,
        }
    }

    fn image_taken(&self) {
        if let WebViewSlot::Open(view) = &self.0.borrow().slot {
            view.image_taken();
        }
    }

    fn cursor(&self) -> Option<CursorStyle> {
        match &self.0.borrow().slot {
            WebViewSlot::Open(view) => view.cursor(),
            WebViewSlot::Unopened(_) | WebViewSlot::Unavailable => None,
        }
    }
}

struct WebViewPresence {
    handle: WebViewHandle,
    presence: u64,
}

impl Drop for WebViewPresence {
    fn drop(&mut self) {
        if self.handle.0.borrow().presence == self.presence {
            self.handle.with_view(|view| view.hide());
        }
    }
}

/// An element that shows a [`WebViewHandle`] in its bounds.
pub struct WebView {
    handle: WebViewHandle,
    style: StyleRefinement,
}

/// Creates an element for `handle`. A handle may be in the tree once per frame.
pub fn web_view(handle: &WebViewHandle) -> WebView {
    WebView {
        handle: handle.clone(),
        style: StyleRefinement::default(),
    }
}

impl Element for WebView {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        let address = Rc::as_ptr(&self.handle.0) as usize;
        Some(ElementId::named_usize(WEB_VIEW_ID, address))
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.refine(&self.style);
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let focus_handle = self.handle.focus_handle(cx);
        window.set_focus_handle(&focus_handle, cx);
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        hitbox: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(global_id) = global_id {
            window.with_element_state(global_id, |presence, _| {
                let presence = match presence {
                    Some(presence) => presence,
                    None => self.handle.arrive(),
                };
                ((), presence)
            });
        }
        self.handle.open(window, cx);
        let visible = bounds.intersect(&hitbox.content_mask.bounds);
        let covered = visible.is_empty() || window.is_covered(hitbox);
        let scale_factor = window.scale_factor();
        if covered {
            self.handle.with_view(|view| view.hide());
        } else {
            let focus_handle = self.handle.focus_handle(cx);
            self.handle.with_view(|view| {
                view.place(
                    bounds,
                    visible,
                    scale_factor,
                    &*hitbox,
                    &focus_handle,
                    window,
                    cx,
                );
            });
        }
        if !covered && let Some(image) = self.handle.image() {
            let painted = window.paint_image(visible, visible, Corners::default(), image, 0, false);
            if painted.is_ok() {
                self.handle.image_taken();
            }
        }
        if !covered && let Some(cursor) = self.handle.cursor() {
            window.set_cursor_style(cursor, hitbox);
        }
        let handle = self.handle.clone();
        window.on_mouse_event(move |_: &MouseDownEvent, _, _, _| {
            handle.with_view(|view| view.release_focus());
        });
    }
}

impl IntoElement for WebView {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Styled for WebView {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}
