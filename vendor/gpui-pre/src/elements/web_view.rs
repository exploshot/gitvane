use crate::{
    App, Bounds, Element, ElementId, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId,
    IntoElement, LayoutId, MouseDownEvent, Pixels, Style, StyleRefinement, Styled, Window,
};
use futures::{StreamExt, channel::mpsc};
use refineable::Refineable;
use std::{cell::RefCell, rc::Rc};

const LOOPBACK_PREFIX: &str = "http://127.0.0.1:";
const URL_PORT_ENDS: [char; 3] = ['/', '?', '#'];
const WEB_VIEW_ID: &str = "web-view";

/// Why a platform cannot show web content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebViewUnavailable {
    /// The platform has no web view.
    Platform,
    /// The network restriction could not be installed, so nothing was loaded.
    Policy,
}

/// What happened inside a web view. Never carries page content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WebViewEvent {
    /// A navigation started.
    Started,
    /// The page finished loading.
    Finished,
    /// The page failed to load.
    Failed,
    /// A navigation, new window or download outside the policy was refused.
    Refused,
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

/// Reports events from the platform to the owner of a [`WebViewHandle`].
pub type WebViewEventSender = mpsc::UnboundedSender<WebViewEvent>;

/// Reports that the page took the keyboard focus from the window.
pub type WebViewFocusSender = mpsc::UnboundedSender<()>;

/// Receives the events of a [`WebViewHandle`].
pub struct WebViewEvents(mpsc::UnboundedReceiver<WebViewEvent>);

impl WebViewEvents {
    /// Waits for the next event. `None` once the handle and its view are gone.
    pub async fn next(&mut self) -> Option<WebViewEvent> {
        self.0.next().await
    }
}

/// A native web view restricted to one loopback port. Dropping it removes the view.
pub trait PlatformWebView {
    /// Loads a URL of the permitted origin.
    fn load(&self, url: &str);
    /// Moves through the history of the page.
    fn navigate(&self, navigation: WebViewNavigation);
    /// Shows the part of `bounds` that lies inside `visible`, in window coordinates.
    fn place(&self, bounds: Bounds<Pixels>, visible: Bounds<Pixels>);
    /// Hides the view and returns its keyboard focus to the window.
    fn hide(&self);
    /// Returns the keyboard focus to the window.
    fn release_focus(&self);
}

/// Whether `url`, in serialized form, belongs to the plain HTTP origin of `port` on 127.0.0.1.
pub fn is_loopback_url(port: u16, url: &str) -> bool {
    url.strip_prefix(LOOPBACK_PREFIX)
        .and_then(|rest| rest.strip_prefix(port.to_string().as_str()))
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(URL_PORT_ENDS))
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
    events: WebViewEventSender,
    slot: WebViewSlot,
    presence: u64,
}

/// Owns one web view that may only show the origin of one loopback port.
#[derive(Clone)]
pub struct WebViewHandle(Rc<RefCell<WebViewState>>);

impl WebViewHandle {
    /// Creates a handle that shows `url` and stays on its origin. `None` unless that origin is
    /// plain HTTP on a port of 127.0.0.1. The native view opens when its element is first painted.
    pub fn new(url: &str) -> Option<(Self, WebViewEvents)> {
        let port = loopback_port(url)?;
        let (events, receiver) = mpsc::unbounded();
        let state = WebViewState {
            port,
            events,
            slot: WebViewSlot::Unopened(url.to_owned()),
            presence: 0,
        };
        Some((Self(Rc::new(RefCell::new(state))), WebViewEvents(receiver)))
    }

    /// Moves through the history of the page.
    pub fn navigate(&self, navigation: WebViewNavigation) {
        if let WebViewSlot::Open(view) = &self.0.borrow().slot {
            view.navigate(navigation);
        }
    }

    fn open(&self, window: &Window, cx: &App) {
        let mut state = self.0.borrow_mut();
        let WebViewSlot::Unopened(url) = &state.slot else {
            return;
        };
        let (focus, mut focused) = mpsc::unbounded();
        let opened = window
            .platform_window
            .open_web_view(state.port, state.events.clone(), focus);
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
                state
                    .events
                    .unbounded_send(WebViewEvent::Unavailable(reason))
                    .ok();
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
        _cx: &mut App,
    ) -> Self::PrepaintState {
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
        self.handle.with_view(|view| {
            if covered {
                view.hide();
            } else {
                view.place(bounds, visible);
            }
        });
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
