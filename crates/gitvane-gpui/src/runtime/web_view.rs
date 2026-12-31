use std::cell::{Cell, RefCell};
use std::io::{ErrorKind, Read, Write};
use std::num::NonZeroU16;
use std::os::fd::OwnedFd;
use std::os::unix::fs::{FileExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, Stdio};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;
use std::thread;
use std::time::{Duration, Instant};

use gpui::{
    App, Bounds, CursorStyle, DispatchPhase, FocusHandle, Hitbox, KeyDownEvent, KeyUpEvent,
    Keystroke, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels,
    PlatformWebView, RenderImage, ScrollDelta, ScrollEvent, Subscription, WebViewEvent,
    WebViewEventSender, WebViewFocusSender, WebViewMessage, WebViewNavigation, WebViewOpener,
    WebViewScript, WebViewUnavailable, Window, loopback_route, set_web_view_opener,
};
use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, fcntl_get_seals, memfd_create};
use rustix::process::{Signal, set_parent_process_death_signal};
use tokio::sync::mpsc;
use webview_wire::{
    AppToHelper, FrameDescriptor, HelperToApp, KeyValue, PageButton, PageCursor, PageEvent,
    PageModifiers, PageNavigation, PagePoint, PageRoute, PageRunScript, PageScript,
    PageScriptChannel, PageScriptMessage, PageScriptMessageLimit, PageScriptSource,
    PageScrollDelta, PageSize, PageUnavailable, PressCount, SlotId, accept_hello, decode, encode,
};

const HELPER_NAME: &str = "gitvane-webview";
const MEMFD_NAME: &str = "gitvane-webview-frames";
const READ_CHUNK_BYTES: usize = 16 * 1024;
const STDERR_BYTE_LIMIT: usize = 16 * 1024;
const EXECUTABLE_BITS: u32 = 0o111;
// WebEventFactoryWPE.cpp multiplies precise deltas by 2.5; divide first so
// the net effect matches the pixels GPUI reported.
const WHEEL_PIXEL_DIVISOR: f64 = 2.5;
// bounded so a flooding helper blocks the read thread instead
// of the app allocating without limit; blocking_send then pushes back on the
// socket itself.
const HELPER_CHANNEL_CAPACITY: usize = 32;
const MESSAGE_YIELD_INTERVAL: usize = 64;
const TERMINATE_GRACE: Duration = Duration::from_secs(2);
const TERMINATE_POLL: Duration = Duration::from_millis(20);
const UNSEALED_MEMORY: &str = "the frame memory could not be sealed";
const PAGE_EDIT_KEYS: [&str; 6] = ["a", "c", "v", "x", "y", "z"];
const NAMED_KEYSYMS: [(&str, u32); 15] = [
    ("enter", 0xff0d),
    ("tab", 0xff09),
    ("backspace", 0xff08),
    ("delete", 0xffff),
    ("escape", 0xff1b),
    ("left", 0xff51),
    ("up", 0xff52),
    ("right", 0xff53),
    ("down", 0xff54),
    ("home", 0xff50),
    ("end", 0xff57),
    ("pageup", 0xff55),
    ("pagedown", 0xff56),
    ("insert", 0xff63),
    ("space", 0x0020),
];

pub fn install(cx: &mut App) {
    set_web_view_opener(cx, Rc::new(LinuxWebViewOpener));
}

struct LinuxWebViewOpener;

impl WebViewOpener for LinuxWebViewOpener {
    fn open(
        &self,
        window: &Window,
        cx: &App,
        port: u16,
        script: Option<&WebViewScript>,
        events: WebViewEventSender,
        _focused: WebViewFocusSender,
    ) -> Result<Box<dyn PlatformWebView>, WebViewUnavailable> {
        let failed = |failure: String| {
            tracing::warn!(%failure, "the page helper did not start");
            events.fail(failure);
            WebViewUnavailable::Missing
        };
        let script =
            script.map(convert_script).transpose().map_err(|error| failed(error.to_string()))?;
        let port = NonZeroU16::new(port).ok_or(WebViewUnavailable::Missing)?;
        let helper = helper_path().ok_or(WebViewUnavailable::Missing)?;
        let (control_tx, control_rx) = mpsc::unbounded_channel::<()>();
        let (helper_tx, helper_rx) = mpsc::channel::<FromHelper>(HELPER_CHANNEL_CAPACITY);
        let launch =
            spawn_helper_process(&helper, helper_tx).map_err(|error| failed(error.to_string()))?;

        let shared = Rc::new(Shared::new(port, control_tx, events, script, launch));
        let foreground = shared.clone();
        window
            .spawn(cx, async move |cx| {
                let mut control = control_rx;
                let mut helper_messages = helper_rx;
                let mut processed: usize = 0;
                loop {
                    tokio::select! {
                        biased;
                        _ = control.recv() => {
                            foreground.terminate_current_child();
                            let _ = cx.update(|window, _| {
                                if let Some(stale) = foreground.image.borrow_mut().take() {
                                    let _ = window.drop_image(stale);
                                }
                            });
                            return;
                        }
                        Some(message) = helper_messages.recv() => {
                            processed += 1;
                            if processed.is_multiple_of(MESSAGE_YIELD_INTERVAL) {
                                YieldOnce::default().await;
                            }
                            let (handled, stale) = foreground.handle(message);
                            if let Some(stale) = stale {
                                let dropped = cx.update(|window, _| {
                                    let _ = window.drop_image(stale);
                                });
                                if dropped.is_err() {
                                    return;
                                }
                            }
                            if matches!(handled, Handled::Refresh)
                                && cx.update(|window, _| window.refresh()).is_err()
                            {
                                return;
                            }
                        }
                    }
                }
            })
            .detach();

        Ok(Box::new(LinuxWebView { shared }))
    }
}

struct LinuxWebView {
    shared: Rc<Shared>,
}

impl PlatformWebView for LinuxWebView {
    fn load(&self, url: &str) {
        self.shared.load_route(url);
    }

    fn navigate(&self, navigation: WebViewNavigation) {
        if !self.shared.opened.get() {
            return;
        }
        let navigation = match navigation {
            WebViewNavigation::Back => PageNavigation::Back,
            WebViewNavigation::Forward => PageNavigation::Forward,
            WebViewNavigation::Reload => PageNavigation::Reload,
        };
        self.shared.enqueue(AppToHelper::Navigate { navigation });
    }

    fn run_script(&self, source: &str) {
        if !self.shared.opened.get() {
            return;
        }
        let Ok(source) = PageRunScript::try_from(source.to_owned()) else {
            return;
        };
        self.shared.enqueue(AppToHelper::RunScript { source });
    }

    fn place(
        &self,
        _bounds: Bounds<Pixels>,
        visible: Bounds<Pixels>,
        scale_factor: f32,
        hitbox: &Hitbox,
        focus: &FocusHandle,
        window: &mut Window,
        cx: &mut App,
    ) {
        let width = f32::from(visible.size.width).round().max(0.0) as u32;
        let height = f32::from(visible.size.height).round().max(0.0) as u32;
        let became_visible = !self.shared.visible.replace(true);
        self.shared.place_size(width, height, scale_factor, became_visible);
        register_input(&self.shared, hitbox, focus, window, cx);
    }

    fn hide(&self) {
        if self.shared.visible.replace(false) {
            self.shared.had_focus.set(false);
            self.shared.send_focus(false);
            if self.shared.opened.get() {
                self.shared.enqueue(AppToHelper::Hide);
            }
        }
    }

    fn release_focus(&self) {}

    fn url(&self) -> Option<String> {
        self.shared.url.borrow().clone()
    }

    fn image(&self) -> Option<Arc<RenderImage>> {
        self.shared.image.borrow().clone()
    }

    fn image_taken(&self) {
        if !self.shared.opened.get() {
            return;
        }
        if let Some(slot) = self.shared.pending_slot.take() {
            self.shared.pending_frame.store(false, Ordering::Release);
            self.shared.enqueue(AppToHelper::Taken { slot });
        }
    }

    fn cursor(&self) -> Option<CursorStyle> {
        Some(match self.shared.cursor.get() {
            PageCursor::Default => CursorStyle::Arrow,
            PageCursor::Pointer => CursorStyle::PointingHand,
            PageCursor::Text => CursorStyle::IBeam,
        })
    }
}

impl Drop for LinuxWebView {
    fn drop(&mut self) {
        self.shared.reported_terminal.set(true);
        self.shared.terminate_current_child();
        let _ = self.shared.control.send(());
    }
}

fn kill_now(mut child: Child) {
    let _ = child.kill();
    thread::spawn(move || {
        let _ = child.wait();
    });
}

// the socket closes first so the helper removes its directory
fn terminate(mut child: Child, socket: UnixStream) {
    let _ = socket.shutdown(std::net::Shutdown::Both);
    thread::spawn(move || {
        let deadline = Instant::now() + TERMINATE_GRACE;
        loop {
            match child.try_wait() {
                Ok(Some(_)) => break,
                Ok(None) if Instant::now() < deadline => thread::sleep(TERMINATE_POLL),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    break;
                }
            }
        }
    });
}

enum Handled {
    Refresh,
    Nothing,
}

// timer(Duration::ZERO) resolves inline, so a real one-turn
// yield needs its own future instead.
#[derive(Default)]
struct YieldOnce(bool);

impl std::future::Future for YieldOnce {
    type Output = ();

    fn poll(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<()> {
        if self.0 {
            return std::task::Poll::Ready(());
        }
        self.0 = true;
        cx.waker().wake_by_ref();
        std::task::Poll::Pending
    }
}

struct Shared {
    port: NonZeroU16,
    to_helper: std_mpsc::Sender<AppToHelper>,
    socket: UnixStream,
    control: mpsc::UnboundedSender<()>,
    child: RefCell<Option<Child>>,
    events: WebViewEventSender,
    script: Option<PageScript>,
    handshake_done: Cell<bool>,
    opened: Cell<bool>,
    visible: Cell<bool>,
    reported_terminal: Cell<bool>,
    route: RefCell<Option<PageRoute>>,
    size: Cell<Option<PageSize>>,
    url: RefCell<Option<String>>,
    image: RefCell<Option<Arc<RenderImage>>>,
    pending_slot: Cell<Option<SlotId>>,
    pending_frame: Arc<AtomicBool>,
    document: Cell<u64>,
    cursor: Cell<PageCursor>,
    had_focus: Cell<bool>,
    pointer_down: Cell<bool>,
    hovered: Cell<bool>,
    key_guard: RefCell<Option<Subscription>>,
}

impl Shared {
    fn new(
        port: NonZeroU16,
        control: mpsc::UnboundedSender<()>,
        events: WebViewEventSender,
        script: Option<PageScript>,
        launch: HelperLaunch,
    ) -> Self {
        Self {
            port,
            to_helper: launch.to_helper,
            socket: launch.socket,
            control,
            child: RefCell::new(Some(launch.child)),
            events,
            script,
            handshake_done: Cell::new(false),
            opened: Cell::new(false),
            visible: Cell::new(false),
            reported_terminal: Cell::new(false),
            route: RefCell::new(None),
            size: Cell::new(None),
            url: RefCell::new(None),
            image: RefCell::new(None),
            pending_slot: Cell::new(None),
            pending_frame: launch.pending_frame,
            document: Cell::new(0),
            cursor: Cell::new(PageCursor::Default),
            had_focus: Cell::new(false),
            pointer_down: Cell::new(false),
            hovered: Cell::new(false),
            key_guard: RefCell::new(None),
        }
    }

    fn enqueue(&self, message: AppToHelper) {
        let _ = self.to_helper.send(message);
    }

    fn terminate_current_child(&self) {
        if let Some(child) = self.child.borrow_mut().take() {
            match self.socket.try_clone() {
                Ok(socket) => terminate(child, socket),
                Err(_) => kill_now(child),
            }
        }
    }

    fn report_crashed(&self) {
        if !self.reported_terminal.replace(true) {
            self.events.send(WebViewEvent::Crashed);
        }
    }

    fn end_session(&self) {
        self.opened.set(false);
        self.terminate_current_child();
        self.report_crashed();
    }

    fn try_open(&self) {
        if self.opened.get() || !self.handshake_done.get() {
            return;
        }
        let route = self.route.borrow().clone();
        let (Some(route), Some(size)) = (route, self.size.get()) else {
            return;
        };
        self.opened.set(true);
        // had_focus may be stale from before the page was
        // open, when send_focus silently dropped it; force the next frame
        // to compare against a known state and resend FocusIn if it holds.
        self.had_focus.set(false);
        self.hovered.set(false);
        self.pointer_down.set(false);
        self.enqueue(AppToHelper::Open {
            port: self.port,
            route,
            size,
            script: self.script.clone(),
        });
        // hidden before the handshake finished; Open alone
        // defaults to visible, so say so explicitly.
        if !self.visible.get() {
            self.enqueue(AppToHelper::Hide);
        }
    }

    fn route_url(&self, route: &PageRoute) -> String {
        format!("http://{}:{}{}", std::net::Ipv4Addr::LOCALHOST, self.port.get(), route.as_str())
    }

    fn page_point(
        &self,
        bounds: Bounds<Pixels>,
        position: gpui::Point<Pixels>,
    ) -> Option<PagePoint> {
        let x = f64::from(position.x - bounds.origin.x);
        let y = f64::from(position.y - bounds.origin.y);
        PagePoint::checked(x, y).ok()
    }

    fn send_focus(&self, focused: bool) {
        if !self.opened.get() {
            return;
        }
        self.enqueue(if focused { AppToHelper::FocusIn } else { AppToHelper::FocusOut });
    }

    fn pointer_moved(&self, bounds: Bounds<Pixels>, event: &MouseMoveEvent) {
        if !self.opened.get() {
            return;
        }
        let inside = bounds.contains(&event.position);
        let was_inside = self.hovered.replace(inside);
        let Some(at) = self.page_point(bounds, event.position) else {
            return;
        };
        let modifiers = page_modifiers(event.modifiers);
        if inside && !was_inside {
            self.enqueue(AppToHelper::PointerEnter { at, modifiers });
        } else if !inside && was_inside {
            self.enqueue(AppToHelper::PointerLeave);
        } else if inside {
            self.enqueue(AppToHelper::PointerMove { at, modifiers });
        }
    }

    fn pointer_pressed(&self, bounds: Bounds<Pixels>, event: &MouseDownEvent) {
        if !self.opened.get() || !bounds.contains(&event.position) {
            return;
        }
        let Some(button) = page_button(event.button) else {
            return;
        };
        let Some(at) = self.page_point(bounds, event.position) else {
            return;
        };
        let Ok(count) = u32::try_from(event.click_count.max(1)) else {
            return;
        };
        let Ok(presses) = PressCount::try_from(count) else {
            return;
        };
        self.pointer_down.set(true);
        let modifiers = page_modifiers(event.modifiers);
        self.enqueue(AppToHelper::PointerButton { down: true, button, at, modifiers, presses });
    }

    fn pointer_released(&self, bounds: Bounds<Pixels>, event: &MouseUpEvent) {
        if !self.opened.get() || !self.pointer_down.replace(false) {
            return;
        }
        let Some(button) = page_button(event.button) else {
            return;
        };
        let Some(at) = self.page_point(bounds, event.position) else {
            return;
        };
        let Ok(count) = u32::try_from(event.click_count.max(1)) else {
            return;
        };
        let Ok(presses) = PressCount::try_from(count) else {
            return;
        };
        let modifiers = page_modifiers(event.modifiers);
        self.enqueue(AppToHelper::PointerButton { down: false, button, at, modifiers, presses });
    }

    fn scrolled(&self, bounds: Bounds<Pixels>, event: &ScrollEvent) {
        if !self.opened.get() || !bounds.contains(&event.position) {
            return;
        }
        let Some(at) = self.page_point(bounds, event.position) else {
            return;
        };
        let (x, y, precise) = match event.delta {
            ScrollDelta::Pixels(point) => (
                f64::from(point.x) / WHEEL_PIXEL_DIVISOR,
                f64::from(point.y) / WHEEL_PIXEL_DIVISOR,
                true,
            ),
            ScrollDelta::Lines(point) => (f64::from(point.x), f64::from(point.y), false),
        };
        let Ok(delta) = PageScrollDelta::checked(x, y, precise) else {
            return;
        };
        let modifiers = page_modifiers(event.modifiers);
        self.enqueue(AppToHelper::Scroll { at, delta, modifiers });
    }

    fn key_changed(&self, down: bool, keystroke: &Keystroke) {
        if !self.opened.get() {
            return;
        }
        let Some(value) = keysym_for(keystroke) else {
            return;
        };
        let Ok(key) = KeyValue::try_from(value) else {
            return;
        };
        let modifiers = page_modifiers(keystroke.modifiers);
        self.enqueue(if down {
            AppToHelper::KeyDown { key, modifiers }
        } else {
            AppToHelper::KeyUp { key, modifiers }
        });
    }

    fn load_route(&self, url: &str) {
        let Some(route) = loopback_route(self.port.get(), url) else {
            return;
        };
        let Ok(route) = PageRoute::try_from(route.to_owned()) else {
            return;
        };
        self.url.replace(Some(url.to_owned()));
        self.route.replace(Some(route.clone()));
        if self.opened.get() {
            self.enqueue(AppToHelper::Load { route });
        } else {
            self.try_open();
        }
    }

    fn place_size(&self, width: u32, height: u32, scale_factor: f32, force: bool) {
        let scale = (f64::from(scale_factor) * f64::from(webview_wire::SCALE_UNIT)).round();
        if !scale.is_finite() || !(0.0..=f64::from(u32::MAX)).contains(&scale) {
            return;
        }
        let fit = |limit: u32, length: u32| {
            u64::from(limit) * u64::from(webview_wire::SCALE_UNIT) / u64::from(length.max(1))
        };
        let scale = (scale as u64)
            .min(fit(webview_wire::MAX_FRAME_WIDTH, width))
            .min(fit(webview_wire::MAX_FRAME_HEIGHT, height));
        let Ok(size) = PageSize::checked(width, height, scale as u32) else {
            return;
        };
        if !force && self.size.get() == Some(size) {
            return;
        }
        self.size.set(Some(size));
        if self.opened.get() {
            self.enqueue(AppToHelper::Place { size });
        } else {
            self.try_open();
        }
    }

    fn handle(&self, message: FromHelper) -> (Handled, Option<Arc<RenderImage>>) {
        match message {
            FromHelper::Hello { version } => {
                if accept_hello(version).is_err() {
                    self.reported_terminal.set(true);
                    self.events.send(WebViewEvent::Unavailable(WebViewUnavailable::Missing));
                    return (Handled::Nothing, None);
                }
                self.enqueue(AppToHelper::Hello { version: webview_wire::PROTOCOL_VERSION });
                self.handshake_done.set(true);
                self.try_open();
                (Handled::Nothing, None)
            }
            FromHelper::Page { event } => {
                match event {
                    PageEvent::Document { number, route } => {
                        self.document.set(number);
                        self.url.replace(Some(self.route_url(&route)));
                        self.route.replace(Some(route));
                        self.events.begin_document();
                    }
                    PageEvent::Routed { route } => {
                        self.url.replace(Some(self.route_url(&route)));
                        self.route.replace(Some(route));
                    }
                    PageEvent::Started => {
                        self.reported_terminal.set(false);
                        self.events.send(WebViewEvent::Started);
                    }
                    PageEvent::Finished => self.events.send(WebViewEvent::Finished),
                    PageEvent::Failed => self.events.send(WebViewEvent::Failed),
                    PageEvent::Refused => self.events.send(WebViewEvent::Refused),
                    PageEvent::Crashed => self.report_crashed(),
                }
                (Handled::Nothing, None)
            }
            FromHelper::Unavailable { reason } => {
                self.reported_terminal.set(true);
                match reason {
                    PageUnavailable::Sandbox => {
                        self.events.send(WebViewEvent::Unavailable(WebViewUnavailable::Sandbox));
                    }
                    PageUnavailable::Policy => {
                        self.events.send(WebViewEvent::Unavailable(WebViewUnavailable::Policy));
                    }
                    PageUnavailable::LeftPreview => self.events.send(WebViewEvent::Left),
                }
                (Handled::Nothing, None)
            }
            FromHelper::Frame { slot, image } => {
                if self.pending_slot.get().is_some() {
                    // a second frame before its predecessor
                    // was returned breaks the one-outstanding-frame rule.
                    self.end_session();
                    return (Handled::Nothing, None);
                }
                let previous = self.image.replace(Some(image));
                self.pending_slot.set(Some(slot));
                (Handled::Refresh, previous)
            }
            FromHelper::Cursor { cursor } => {
                self.cursor.set(cursor);
                (Handled::Refresh, None)
            }
            FromHelper::Script { message } => {
                let current = self.document.get();
                match message {
                    PageScriptMessage::Text { text, document } if document == current => {
                        self.events.post(WebViewMessage::Text(text.into()));
                    }
                    PageScriptMessage::Refused { document } if document == current => {
                        self.events.post(WebViewMessage::Refused);
                    }
                    PageScriptMessage::Text { .. } | PageScriptMessage::Refused { .. } => {}
                }
                (Handled::Nothing, None)
            }
            FromHelper::Ended { diagnostics } => {
                if let Some(diagnostics) = diagnostics.filter(|text| !text.is_empty()) {
                    self.events.fail(diagnostics);
                }
                self.end_session();
                (Handled::Nothing, None)
            }
        }
    }
}

enum FromHelper {
    Hello { version: u16 },
    Page { event: PageEvent },
    Unavailable { reason: PageUnavailable },
    Frame { slot: SlotId, image: Arc<RenderImage> },
    Cursor { cursor: PageCursor },
    Script { message: PageScriptMessage },
    Ended { diagnostics: Option<String> },
}

fn helper_path() -> Option<PathBuf> {
    let executable = std::env::current_exe().ok()?;
    let executable = std::fs::canonicalize(executable).ok()?;
    let parent = executable.parent()?;
    let path = parent.join(HELPER_NAME);
    let metadata = std::fs::symlink_metadata(&path).ok()?;
    (metadata.is_file() && metadata.permissions().mode() & EXECUTABLE_BITS != 0).then_some(path)
}

fn convert_script(script: &WebViewScript) -> shared_errors::Result<PageScript> {
    let message_limit = u32::try_from(script.message_limit)
        .map_err(|_| shared_errors::Error::WebviewWire {
            reason: shared_errors::WebviewWireRejection::ScriptTooLarge,
        })
        .and_then(PageScriptMessageLimit::try_from)?;
    Ok(PageScript {
        source: PageScriptSource::try_from(script.source.clone())?,
        channel: PageScriptChannel::try_from(script.channel.clone())?,
        message_limit,
    })
}

fn page_button(button: MouseButton) -> Option<PageButton> {
    match button {
        MouseButton::Left => Some(PageButton::Left),
        MouseButton::Right => Some(PageButton::Right),
        MouseButton::Middle => Some(PageButton::Middle),
        MouseButton::Navigate(_) => None,
    }
}

fn page_modifiers(modifiers: Modifiers) -> PageModifiers {
    PageModifiers {
        shift: modifiers.shift,
        control: modifiers.control,
        alt: modifiers.alt,
        meta: modifiers.platform,
    }
}

fn keysym_for(keystroke: &Keystroke) -> Option<u32> {
    if let Some((_, value)) = NAMED_KEYSYMS.iter().find(|(name, _)| *name == keystroke.key) {
        return Some(*value);
    }
    let text = match keystroke.key_char.as_deref() {
        Some(text) => text,
        None => keystroke.key.as_str(),
    };
    let mut chars = text.chars();
    let (Some(character), None) = (chars.next(), chars.next()) else {
        return None;
    };
    let codepoint = character as u32;
    Some(if codepoint <= 0xff { codepoint } else { 0x0100_0000 + codepoint })
}

fn register_input(
    shared: &Rc<Shared>,
    hitbox: &Hitbox,
    focus: &FocusHandle,
    window: &mut Window,
    cx: &mut App,
) {
    ensure_shortcut_guard(shared, focus, cx);

    let focused = focus.is_focused(window) && window.is_window_active();
    if focused != shared.had_focus.replace(focused) {
        shared.send_focus(focused);
    }

    let bounds = hitbox.bounds.intersect(&hitbox.content_mask.bounds);

    let moved = shared.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, _| {
        if phase == DispatchPhase::Bubble {
            moved.pointer_moved(bounds, event);
        }
    });

    let pressed = shared.clone();
    let focus_on_press = focus.clone();
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        if bounds.contains(&event.position) {
            window.focus(&focus_on_press, cx);
            // keep the app root's own track_focus from
            // taking the focus back from the page on the same click.
            window.prevent_default();
        }
        pressed.pointer_pressed(bounds, event);
    });

    let released = shared.clone();
    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, _| {
        if phase == DispatchPhase::Bubble {
            released.pointer_released(bounds, event);
        }
    });

    let scrolled = shared.clone();
    window.on_mouse_event(move |event: &ScrollEvent, phase, _, _| {
        if phase == DispatchPhase::Bubble {
            scrolled.scrolled(bounds, event);
        }
    });

    window.on_key_event(move |event: &KeyDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && event.keystroke.key == crate::element_ids::KEY_ESCAPE {
            window.blur(cx);
        }
    });

    let key_up = shared.clone();
    window.on_key_event(move |event: &KeyUpEvent, phase, _, _| {
        if phase == DispatchPhase::Bubble {
            key_up.key_changed(false, &event.keystroke);
        }
    });
}

// stop_propagation here skips the bubble-phase on_key_event
// listeners too (vendor window.rs finish_dispatch_key_event), so the page's
// own KeyDown must be sent from here, not from that listener.
fn ensure_shortcut_guard(shared: &Rc<Shared>, focus: &FocusHandle, cx: &mut App) {
    if shared.key_guard.borrow().is_some() {
        return;
    }
    let guarded_focus = focus.clone();
    let guarded_shared = Rc::downgrade(shared);
    let guard = cx.intercept_keystrokes(move |event, window, cx| {
        let Some(guarded_shared) = guarded_shared.upgrade() else {
            return;
        };
        let is_escape = event.keystroke.key == crate::element_ids::KEY_ESCAPE;
        let modifiers = event.keystroke.modifiers;
        let app_shortcut = (modifiers.control || modifiers.platform)
            && !PAGE_EDIT_KEYS.contains(&event.keystroke.key.as_str())
            && !cx
                .key_bindings()
                .borrow()
                .bindings_for_input(std::slice::from_ref(&event.keystroke), &window.context_stack())
                .0
                .is_empty();
        if is_escape
            || app_shortcut
            || !guarded_shared.visible.get()
            || !guarded_focus.is_focused(window)
        {
            return;
        }
        guarded_shared.key_changed(true, &event.keystroke);
        cx.stop_propagation();
    });
    shared.key_guard.replace(Some(guard));
}

struct FrameMemory {
    for_app: std::fs::File,
    for_helper: std::fs::File,
}

fn open_frame_memory() -> std::io::Result<FrameMemory> {
    let flags = MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING;
    let memfd = memfd_create(MEMFD_NAME, flags)?;
    let memfd = std::fs::File::from(memfd);
    memfd.set_len(webview_wire::FRAME_MEMORY_BYTES)?;
    fcntl_add_seals(&memfd, SealFlags::SHRINK | SealFlags::GROW)?;
    if !fcntl_get_seals(&memfd)?.contains(SealFlags::SHRINK | SealFlags::GROW) {
        return Err(std::io::Error::other(UNSEALED_MEMORY));
    }
    let for_helper = memfd.try_clone()?;
    Ok(FrameMemory { for_app: memfd, for_helper })
}

struct HelperLaunch {
    child: Child,
    to_helper: std_mpsc::Sender<AppToHelper>,
    socket: UnixStream,
    pending_frame: Arc<AtomicBool>,
}

fn spawn_helper_process(
    helper: &Path,
    helper_tx: mpsc::Sender<FromHelper>,
) -> std::io::Result<HelperLaunch> {
    let memory = open_frame_memory()?;
    let (app_side, helper_side) = UnixStream::pair()?;

    let mut command = shared_types::child_environment::command(helper);
    // a cleared environment with only the few variables the
    // helper needs, not the app's own (tokens included).
    command.env_clear();
    for name in webview_wire::HELPER_PRESERVED_VARIABLES {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    if let Some(value) = std::env::var_os(webview_wire::HELPER_RUNTIME_DIRECTORY_VARIABLE) {
        command.env(webview_wire::HELPER_RUNTIME_DIRECTORY_VARIABLE, value);
    }
    command.current_dir("/");
    command.stdin(Stdio::from(OwnedFd::from(helper_side)));
    command.stdout(Stdio::from(memory.for_helper));
    command.stderr(Stdio::piped());
    unsafe {
        command.pre_exec(|| {
            set_parent_process_death_signal(Some(Signal::TERM)).map_err(std::io::Error::from)
        });
    }
    let mut child = command.spawn()?;
    let streams = child
        .stderr
        .take()
        .ok_or(std::io::Error::from(ErrorKind::BrokenPipe))
        .and_then(|stderr| Ok((stderr, app_side.try_clone()?, app_side.try_clone()?)));
    let (stderr, writer_stream, shutdown_socket) = match streams {
        Ok(streams) => streams,
        Err(error) => {
            kill_now(child);
            return Err(error);
        }
    };

    let (diagnostics_tx, diagnostics) = std_mpsc::channel::<String>();
    thread::spawn(move || drain_stderr(stderr, diagnostics_tx));
    let (to_helper_tx, to_helper_rx) = std_mpsc::channel::<AppToHelper>();
    thread::spawn(move || write_loop(writer_stream, to_helper_rx));
    let pending_frame = Arc::new(AtomicBool::new(false));
    let read_pending_frame = pending_frame.clone();
    thread::spawn(move || {
        read_loop(app_side, memory.for_app, &helper_tx, read_pending_frame);
        let diagnostics = diagnostics.recv_timeout(TERMINATE_GRACE).ok();
        let _ = helper_tx.blocking_send(FromHelper::Ended { diagnostics });
    });

    Ok(HelperLaunch { child, to_helper: to_helper_tx, socket: shutdown_socket, pending_frame })
}

fn write_loop(mut stream: UnixStream, messages: std_mpsc::Receiver<AppToHelper>) {
    while let Ok(message) = messages.recv() {
        let Ok(bytes) = encode(&message) else {
            continue;
        };
        if stream.write_all(&bytes).is_err() {
            return;
        }
    }
}

fn read_loop(
    mut stream: UnixStream,
    memory: std::fs::File,
    helper_tx: &mpsc::Sender<FromHelper>,
    pending_frame: Arc<AtomicBool>,
) {
    let mut pending = Vec::new();
    'outer: loop {
        loop {
            match decode::<HelperToApp>(&mut pending) {
                Ok(Some(message)) => {
                    let forwarded = match message {
                        HelperToApp::Hello { version } => FromHelper::Hello { version },
                        HelperToApp::Page { event } => FromHelper::Page { event },
                        HelperToApp::Unavailable { reason } => FromHelper::Unavailable { reason },
                        HelperToApp::Frame { frame: descriptor } => {
                            // reject a flood before the copy.
                            if pending_frame.swap(true, Ordering::AcqRel) {
                                break 'outer;
                            }
                            match read_frame(&memory, descriptor) {
                                Some(image) => FromHelper::Frame { slot: descriptor.slot(), image },
                                None => break 'outer,
                            }
                        }
                        HelperToApp::Cursor { cursor } => FromHelper::Cursor { cursor },
                        HelperToApp::Script { message } => FromHelper::Script { message },
                    };
                    // blocking_send backpressures the read
                    // thread itself, which in turn backpressures the socket.
                    if helper_tx.blocking_send(forwarded).is_err() {
                        break 'outer;
                    }
                }
                Ok(None) => break,
                Err(_) => break 'outer,
            }
        }
        let mut chunk = [0u8; READ_CHUNK_BYTES];
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => pending.extend_from_slice(&chunk[..read]),
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

fn read_frame(memory: &std::fs::File, descriptor: FrameDescriptor) -> Option<Arc<RenderImage>> {
    let byte_len = usize::try_from(descriptor.byte_len()).ok()?;
    let mut raw = vec![0u8; byte_len];
    memory.read_exact_at(&mut raw, descriptor.slot().offset()).ok()?;
    let width = descriptor.width();
    let height = descriptor.height();
    let stride = usize::try_from(descriptor.stride()).ok()?;
    let row_bytes = usize::try_from(width.checked_mul(webview_wire::BYTES_PER_PIXEL)?).ok()?;
    let height_usize = usize::try_from(height).ok()?;
    let packed = if stride == row_bytes {
        raw
    } else {
        let mut packed = Vec::with_capacity(row_bytes.checked_mul(height_usize)?);
        for row in 0..height_usize {
            let start = row.checked_mul(stride)?;
            packed.extend_from_slice(raw.get(start..start.checked_add(row_bytes)?)?);
        }
        packed
    };
    let buffer = image::RgbaImage::from_raw(width, height, packed)?;
    Some(Arc::new(RenderImage::new([image::Frame::new(buffer)])))
}

fn drain_stderr(mut stderr: ChildStderr, diagnostics: std_mpsc::Sender<String>) {
    let mut tail = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match stderr.read(&mut chunk) {
            Ok(0) => break,
            Ok(read) => {
                tail.extend_from_slice(&chunk[..read]);
                tail.drain(..tail.len().saturating_sub(STDERR_BYTE_LIMIT));
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => {
                tail.extend_from_slice(error.to_string().as_bytes());
                break;
            }
        }
    }
    let tail = String::from_utf8_lossy(&tail).trim().to_owned();
    if !tail.is_empty() {
        tracing::warn!(%tail, "the page helper reported diagnostics");
    }
    let _ = diagnostics.send(tail);
}
