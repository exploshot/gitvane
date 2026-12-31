mod engine;

use std::cell::{Cell, RefCell};
use std::ffi::{c_char, c_int, c_uint, c_void};
use std::num::NonZeroU16;
use std::path::Path;
use std::ptr;

use webview_wire::{
    AppToHelper, HelperToApp, KeyValue, PageButton, PageEvent, PageModifiers, PageNavigation,
    PagePoint, PageScriptMessage, PageScrollDelta, PageSize, PageUnavailable, PressCount, SlotId,
};

use crate::channel::{Channel, Opening};
use crate::error::{Error, Result, engine_error, protocol_error};
use crate::events::EventPacer;
use crate::frames::{FrameMemory, FramePacer};
use crate::policy::{self, DeadProxy};
use crate::{isolation, sys};
use engine::{MainLoop, Object};

const EVENT_INTERVAL_MILLISECONDS: c_uint = 100;
const ISOLATION_INTERVAL_SECONDS: c_uint = 2;
const TERMINATION_SIGNAL: c_int = 15;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Stage {
    Restricting,
    Probing,
    Showing,
    Crashed,
    Closed,
}

struct Page<'app> {
    channel: &'app Channel,
    memory: &'app FrameMemory,
    main_loop: MainLoop,
    port: NonZeroU16,
    next_url: RefCell<String>,
    stage: Cell<Stage>,
    has_document: Cell<bool>,
    isolated: Cell<bool>,
    load_failed: Cell<bool>,
    web_view: Cell<*mut sys::WebKitWebView>,
    view: Cell<*mut sys::WPEView>,
    buffer: Cell<*mut sys::WPEBuffer>,
    pacer: RefCell<FramePacer>,
    events: RefCell<EventPacer>,
    failure: RefCell<Option<Error>>,
    document: Cell<u64>,
    last_cursor: Cell<Option<webview_wire::PageCursor>>,
    script_message_limit: Cell<u32>,
}

pub fn show(
    channel: &Channel,
    memory: &FrameMemory,
    opening: Opening,
    directory: &Path,
) -> Result<()> {
    let page = Page {
        channel,
        memory,
        main_loop: MainLoop::new()?,
        port: opening.port,
        next_url: RefCell::new(policy::page_url(opening.port, &opening.route)),
        stage: Cell::new(Stage::Restricting),
        has_document: Cell::new(false),
        isolated: Cell::new(false),
        load_failed: Cell::new(false),
        web_view: Cell::new(ptr::null_mut()),
        view: Cell::new(ptr::null_mut()),
        buffer: Cell::new(ptr::null_mut()),
        pacer: RefCell::new(FramePacer::new()?),
        events: RefCell::new(EventPacer::default()),
        failure: RefCell::new(None),
        document: Cell::new(0),
        last_cursor: Cell::new(None),
        script_message_limit: Cell::new(0),
    };
    let data = (&raw const page).cast_mut().cast::<c_void>();
    let proxy = DeadProxy::reserve()?;
    let session = engine::private_session(opening.port, &proxy)?;
    let settings = engine::restricted_settings()?;
    unsafe {
        let display = Object::adopt(sys::wpe_display_headless_new(), "no display")?;
        let manager = Object::adopt(sys::webkit_user_content_manager_new(), "no filter manager")?;
        if let Some(script) = &opening.script {
            engine::install_script(manager.as_ptr(), script)?;
            page.script_message_limit.set(script.message_limit.get());
            let detailed =
                engine::c_string(format!("script-message-received::{}", script.channel.as_str()))?;
            engine::connect(
                manager.as_ptr().cast(),
                detailed.as_c_str(),
                on_script_message as *const (),
                data,
            )?;
        }
        let web_view = engine::open_view(&display, &session, &settings, &manager)?;
        let view = sys::webkit_web_view_get_wpe_view(web_view.as_ptr());
        if view.is_null() {
            return Err(engine_error("the web view has no surface"));
        }
        page.web_view.set(web_view.as_ptr());
        page.view.set(view);
        let page_signals = [
            (c"decide-policy", on_decide_policy as *const ()),
            (c"permission-request", on_permission_request as *const ()),
            (c"load-changed", on_load_changed as *const ()),
            (c"load-failed", on_load_failed as *const ()),
            (c"web-process-terminated", on_page_process_ended as *const ()),
            (c"notify::uri", on_address_changed as *const ()),
            (c"mouse-target-changed", on_mouse_target_changed as *const ()),
        ];
        for (signal, handler) in page_signals {
            engine::connect(web_view.as_ptr().cast(), signal, handler, data)?;
        }
        engine::connect(
            session.as_ptr().cast(),
            c"download-started",
            on_download_started as *const (),
            data,
        )?;
        engine::connect(view.cast(), c"buffer-rendered", on_buffer_rendered as *const (), data)?;
        page.place(opening.size)?;
        engine::compile_filter(opening.port, directory, on_filter_compiled, data)?;
        sys::g_unix_fd_add(
            channel.descriptor(),
            sys::G_IO_IN | sys::G_IO_HUP | sys::G_IO_ERR,
            Some(on_app_message),
            data,
        );
        sys::g_timeout_add_seconds(ISOLATION_INTERVAL_SECONDS, Some(on_isolation_due), data);
        sys::g_unix_signal_add(TERMINATION_SIGNAL, Some(on_termination), data);
        if page.stage.get() != Stage::Closed {
            page.main_loop.run();
        }
        page.stage.set(Stage::Closed);
        page.keep_buffer(ptr::null_mut());
    }
    match page.failure.take() {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

impl Drop for Page<'_> {
    fn drop(&mut self) {
        self.keep_buffer(ptr::null_mut());
    }
}

impl Page<'_> {
    fn close(&self) {
        self.stage.set(Stage::Closed);
        self.main_loop.quit();
    }

    fn settle(&self, outcome: Result<()>) {
        if let Err(error) = outcome {
            if self.stage.get() != Stage::Closed {
                self.failure.replace(Some(error));
            }
            self.close();
        }
    }

    fn report(&self, event: PageEvent) -> Result<()> {
        let starts_interval = self.events.borrow_mut().starts_interval(event);
        if !starts_interval {
            return Ok(());
        }
        let data = ptr::from_ref(self).cast_mut().cast();
        unsafe { sys::g_timeout_add(EVENT_INTERVAL_MILLISECONDS, Some(on_events_due), data) };
        self.send_events()
    }

    fn send_events(&self) -> Result<()> {
        let events = self.events.borrow_mut().take();
        events.into_iter().try_for_each(|event| self.channel.send(&HelperToApp::Page { event }))
    }

    fn receive(&self) -> Result<()> {
        if !self.channel.fill()? {
            self.close();
            return Ok(());
        }
        while let Some(message) = self.channel.queued()? {
            self.obey(message)?;
        }
        Ok(())
    }

    fn obey(&self, message: AppToHelper) -> Result<()> {
        match message {
            AppToHelper::Load { route } => {
                self.next_url.replace(policy::page_url(self.port, &route));
                match self.stage.get() {
                    Stage::Showing => self.load_next(),
                    Stage::Crashed => self.probe(),
                    Stage::Restricting | Stage::Probing | Stage::Closed => Ok(()),
                }
            }
            AppToHelper::Navigate { navigation } => match self.stage.get() {
                Stage::Showing => {
                    self.navigate(navigation);
                    Ok(())
                }
                Stage::Crashed => self.probe(),
                Stage::Restricting | Stage::Probing | Stage::Closed => Ok(()),
            },
            AppToHelper::Place { size } => self.place(size),
            AppToHelper::Hide => {
                unsafe { sys::wpe_view_set_visible(self.view.get(), sys::FALSE) };
                Ok(())
            }
            AppToHelper::Taken { slot } => {
                let next = self.pacer.borrow_mut().taken(slot)?;
                self.show_frame(next)
            }
            AppToHelper::RunScript { source } => self.run_script(source.as_str()),
            AppToHelper::PointerEnter { at, modifiers } => {
                self.pointer_motion(sys::WPE_EVENT_POINTER_ENTER, at, modifiers)
            }
            AppToHelper::PointerLeave => {
                let origin = PagePoint::checked(0.0, 0.0)?;
                let none = PageModifiers { shift: false, control: false, alt: false, meta: false };
                self.pointer_motion(sys::WPE_EVENT_POINTER_LEAVE, origin, none)
            }
            AppToHelper::PointerMove { at, modifiers } => {
                self.pointer_motion(sys::WPE_EVENT_POINTER_MOVE, at, modifiers)
            }
            AppToHelper::PointerButton { down, button, at, modifiers, presses } => {
                self.pointer_button(down, button, at, modifiers, presses)
            }
            AppToHelper::Scroll { at, delta, modifiers } => self.scroll(at, delta, modifiers),
            AppToHelper::KeyDown { key, modifiers } => {
                self.key(sys::WPE_EVENT_KEYBOARD_KEY_DOWN, key, modifiers)
            }
            AppToHelper::KeyUp { key, modifiers } => {
                self.key(sys::WPE_EVENT_KEYBOARD_KEY_UP, key, modifiers)
            }
            AppToHelper::FocusIn => {
                unsafe { sys::wpe_view_focus_in(self.view.get()) };
                Ok(())
            }
            AppToHelper::FocusOut => {
                unsafe { sys::wpe_view_focus_out(self.view.get()) };
                Ok(())
            }
            AppToHelper::Hello { .. } | AppToHelper::Open { .. } => {
                Err(protocol_error("the page is already open"))
            }
        }
    }

    fn run_script(&self, source: &str) -> Result<()> {
        if self.stage.get() != Stage::Showing {
            return Ok(());
        }
        unsafe { engine::run_script(self.web_view.get(), source) }
    }

    fn pointer_motion(&self, kind: c_uint, at: PagePoint, modifiers: PageModifiers) -> Result<()> {
        if self.stage.get() != Stage::Showing {
            return Ok(());
        }
        let time = engine::monotonic_event_time();
        unsafe {
            engine::pointer_motion(
                self.view.get(),
                kind,
                time,
                engine::wpe_modifiers(modifiers),
                at,
            )
        }
    }

    fn pointer_button(
        &self,
        down: bool,
        button: PageButton,
        at: PagePoint,
        modifiers: PageModifiers,
        presses: PressCount,
    ) -> Result<()> {
        if self.stage.get() != Stage::Showing {
            return Ok(());
        }
        let time = engine::monotonic_event_time();
        unsafe {
            engine::pointer_button(
                self.view.get(),
                down,
                time,
                engine::wpe_modifiers(modifiers),
                engine::wpe_button(button),
                at,
                presses.get(),
            )
        }
    }

    fn scroll(
        &self,
        at: PagePoint,
        delta: PageScrollDelta,
        modifiers: PageModifiers,
    ) -> Result<()> {
        if self.stage.get() != Stage::Showing {
            return Ok(());
        }
        let time = engine::monotonic_event_time();
        unsafe {
            engine::scroll(self.view.get(), time, engine::wpe_modifiers(modifiers), delta, at)
        }
    }

    fn key(&self, kind: c_uint, key: KeyValue, modifiers: PageModifiers) -> Result<()> {
        if self.stage.get() != Stage::Showing {
            return Ok(());
        }
        let time = engine::monotonic_event_time();
        unsafe {
            engine::key(self.view.get(), kind, time, engine::wpe_modifiers(modifiers), key.get())
        }
    }

    fn script_message(&self, value: *mut sys::JSCValue) -> Result<()> {
        // flush a pending, paced Document before this message so
        // the app adopts the document number the message itself carries.
        self.send_events()?;
        let document = self.document.get();
        let limit = self.script_message_limit.get();
        let text = unsafe { engine::script_message_text(value) };
        let within_limit = |text: &String| {
            u32::try_from(text.encode_utf16().count()).is_ok_and(|units| units <= limit)
        };
        let message = match text.filter(within_limit) {
            Some(text) => PageScriptMessage::Text { text: text.try_into()?, document },
            None => PageScriptMessage::Refused { document },
        };
        self.channel.send(&HelperToApp::Script { message })
    }

    fn mouse_target_changed(&self, hit_test_result: *mut sys::WebKitHitTestResult) -> Result<()> {
        let cursor = unsafe { engine::page_cursor(hit_test_result) };
        if self.last_cursor.replace(Some(cursor)) == Some(cursor) {
            return Ok(());
        }
        self.channel.send(&HelperToApp::Cursor { cursor })
    }

    fn navigate(&self, navigation: PageNavigation) {
        let web_view = self.web_view.get();
        unsafe {
            match navigation {
                PageNavigation::Back => sys::webkit_web_view_go_back(web_view),
                PageNavigation::Forward => sys::webkit_web_view_go_forward(web_view),
                PageNavigation::Reload => sys::webkit_web_view_reload(web_view),
            }
        }
    }

    fn probe(&self) -> Result<()> {
        self.stage.set(Stage::Probing);
        self.load_url(policy::EMPTY_PAGE)
    }

    fn load_next(&self) -> Result<()> {
        let url = self.next_url.borrow().clone();
        self.load_url(&url)
    }

    fn own_url(&self) -> Option<&str> {
        unsafe { engine::text(sys::webkit_web_view_get_uri(self.web_view.get())) }
            .filter(|url| policy::is_own_page(self.port, url))
    }

    fn load_url(&self, url: &str) -> Result<()> {
        let url = engine::c_string(url)?;
        unsafe { sys::webkit_web_view_load_uri(self.web_view.get(), url.as_ptr()) };
        Ok(())
    }

    fn place(&self, size: PageSize) -> Result<()> {
        let length = |value: u32| {
            c_int::try_from(value).map_err(|_| protocol_error("the page is too large"))
        };
        let (width, height) = (length(size.width())?, length(size.height())?);
        unsafe {
            engine::resize(self.view.get(), width, height, size.scale_factor())?;
            sys::wpe_view_set_visible(self.view.get(), sys::TRUE);
        }
        Ok(())
    }

    fn may_open(&self, url: &str) -> bool {
        match self.stage.get() {
            Stage::Probing => url == policy::EMPTY_PAGE,
            Stage::Showing => policy::may_navigate(self.port, url),
            Stage::Restricting | Stage::Crashed | Stage::Closed => false,
        }
    }

    fn decide(&self, decision: *mut sys::WebKitPolicyDecision, kind: c_uint) -> Result<()> {
        let url = match kind {
            sys::WEBKIT_POLICY_DECISION_TYPE_NAVIGATION_ACTION => unsafe {
                engine::navigation_url(decision)
            },
            sys::WEBKIT_POLICY_DECISION_TYPE_RESPONSE => unsafe {
                engine::shown_response_url(decision)
            },
            _ => None,
        };
        if url.is_some_and(|url| self.may_open(url)) {
            unsafe { sys::webkit_policy_decision_use(decision) };
            return Ok(());
        }
        unsafe { sys::webkit_policy_decision_ignore(decision) };
        self.refused()
    }

    fn refused(&self) -> Result<()> {
        match self.stage.get() {
            Stage::Showing => self.report(PageEvent::Refused),
            Stage::Crashed | Stage::Closed => Ok(()),
            Stage::Restricting | Stage::Probing => Err(PageUnavailable::Policy.into()),
        }
    }

    fn filter_compiled(&self, store: *mut c_void, result: *mut sys::GAsyncResult) -> Result<()> {
        if self.stage.get() != Stage::Restricting {
            return Err(PageUnavailable::Policy.into());
        }
        unsafe { engine::install_filter(store, result, self.web_view.get()) }?;
        self.probe()
    }

    fn load_changed(&self, change: c_uint) -> Result<()> {
        match (self.stage.get(), change) {
            (Stage::Probing, sys::WEBKIT_LOAD_FINISHED) => {
                isolation::require_page_isolation()?;
                self.stage.set(Stage::Showing);
                self.load_next()
            }
            (Stage::Showing, sys::WEBKIT_LOAD_STARTED) => {
                isolation::refuse_shared_network()?;
                self.isolated.set(false);
                self.load_failed.set(false);
                self.report(PageEvent::Started)
            }
            (Stage::Showing, sys::WEBKIT_LOAD_COMMITTED) => {
                self.isolated.set(false);
                self.require_isolation()?;
                let Some(url) = self.own_url() else {
                    return Err(PageUnavailable::LeftPreview.into());
                };
                let route = policy::page_route(self.port, url)?;
                self.has_document.set(true);
                self.document.set(self.document.get() + 1);
                self.report(PageEvent::Document { number: self.document.get(), route })
            }
            (Stage::Showing, sys::WEBKIT_LOAD_FINISHED) => {
                isolation::refuse_shared_network()?;
                if self.load_failed.get() { Ok(()) } else { self.report(PageEvent::Finished) }
            }
            _ => Ok(()),
        }
    }

    fn address_changed(&self) -> Result<()> {
        match self.own_url() {
            Some(url) if self.stage.get() == Stage::Showing => {
                let route = policy::page_route(self.port, url)?;
                self.report(PageEvent::Routed { route })
            }
            _ => Ok(()),
        }
    }

    fn load_ended_early(&self, error: *const sys::GError) -> Result<()> {
        match self.stage.get() {
            Stage::Crashed | Stage::Closed => Ok(()),
            Stage::Restricting | Stage::Probing => Err(PageUnavailable::Policy.into()),
            Stage::Showing => {
                self.load_failed.set(true);
                if unsafe { engine::was_superseded(error) } {
                    Ok(())
                } else {
                    self.report(PageEvent::Failed)
                }
            }
        }
    }

    fn page_process_ended(&self) -> Result<()> {
        match self.stage.get() {
            Stage::Crashed | Stage::Closed => Ok(()),
            Stage::Restricting | Stage::Probing => Err(PageUnavailable::Sandbox.into()),
            Stage::Showing => {
                if let Some(url) = self.own_url() {
                    self.next_url.replace(url.to_owned());
                }
                self.stage.set(Stage::Crashed);
                self.has_document.set(false);
                self.isolated.set(false);
                self.last_cursor.set(None);
                self.pacer.borrow_mut().forget_change();
                self.keep_buffer(ptr::null_mut());
                self.report(PageEvent::Crashed)
            }
        }
    }

    fn keep_buffer(&self, buffer: *mut sys::WPEBuffer) {
        unsafe {
            if !buffer.is_null() {
                sys::g_object_ref(buffer.cast());
            }
            let previous = self.buffer.replace(buffer);
            if !previous.is_null() {
                sys::g_object_unref(previous.cast());
            }
        }
    }

    fn buffer_rendered(&self, buffer: *mut sys::WPEBuffer) -> Result<()> {
        if self.stage.get() != Stage::Showing || !self.has_document.get() {
            return Ok(());
        }
        if buffer.is_null() {
            return Err(engine_error("a frame is missing"));
        }
        // a frame of a web process not yet proven isolated is never shown
        self.require_isolation()?;
        self.keep_buffer(buffer);
        let next = self.pacer.borrow_mut().changed()?;
        self.show_frame(next)
    }

    fn require_isolation(&self) -> Result<()> {
        if !self.isolated.get() {
            isolation::require_page_isolation()?;
            self.isolated.set(true);
        }
        Ok(())
    }

    fn show_frame(&self, slot: Option<SlotId>) -> Result<()> {
        let Some(slot) = slot else {
            return Ok(());
        };
        let frame = unsafe { engine::copy_frame(self.buffer.get(), slot, self.memory) }?;
        self.send_events()?;
        self.channel.send(&HelperToApp::Frame { frame })
    }
}

unsafe fn settle(data: *mut c_void, act: impl FnOnce(&Page<'_>) -> Result<()>) {
    let page = unsafe { &*data.cast_const().cast::<Page<'_>>() };
    page.settle(act(page));
}

unsafe extern "C" fn on_app_message(_: c_int, _: c_uint, data: *mut c_void) -> sys::GBoolean {
    unsafe {
        settle(data, |page| page.receive());
        let page = &*data.cast_const().cast::<Page<'_>>();
        if page.stage.get() == Stage::Closed { sys::FALSE } else { sys::TRUE }
    }
}

unsafe extern "C" fn on_events_due(data: *mut c_void) -> sys::GBoolean {
    unsafe {
        let page = &*data.cast_const().cast::<Page<'_>>();
        if page.stage.get() == Stage::Closed || !page.events.borrow_mut().needs_next_interval() {
            return sys::FALSE;
        }
        settle(data, |page| page.send_events());
    }
    sys::TRUE
}

unsafe extern "C" fn on_termination(data: *mut c_void) -> sys::GBoolean {
    unsafe { (*data.cast_const().cast::<Page<'_>>()).close() };
    sys::TRUE
}

unsafe extern "C" fn on_isolation_due(data: *mut c_void) -> sys::GBoolean {
    unsafe { settle(data, |_| isolation::refuse_shared_network()) };
    sys::TRUE
}

unsafe extern "C" fn on_filter_compiled(
    store: *mut c_void,
    result: *mut sys::GAsyncResult,
    data: *mut c_void,
) {
    unsafe { settle(data, |page| page.filter_compiled(store, result)) };
}

unsafe extern "C" fn on_decide_policy(
    _: *mut sys::WebKitWebView,
    decision: *mut sys::WebKitPolicyDecision,
    kind: c_uint,
    data: *mut c_void,
) -> sys::GBoolean {
    unsafe { settle(data, |page| page.decide(decision, kind)) };
    sys::TRUE
}

unsafe extern "C" fn on_permission_request(
    _: *mut sys::WebKitWebView,
    request: *mut c_void,
    _: *mut c_void,
) -> sys::GBoolean {
    unsafe { sys::webkit_permission_request_deny(request) };
    sys::TRUE
}

unsafe extern "C" fn on_download_started(
    _: *mut sys::WebKitNetworkSession,
    download: *mut c_void,
    data: *mut c_void,
) {
    unsafe {
        sys::webkit_download_cancel(download);
        settle(data, |page| page.refused());
    }
}

unsafe extern "C" fn on_load_changed(
    _: *mut sys::WebKitWebView,
    change: c_uint,
    data: *mut c_void,
) {
    unsafe { settle(data, |page| page.load_changed(change)) };
}

unsafe extern "C" fn on_load_failed(
    _: *mut sys::WebKitWebView,
    _: c_uint,
    _: *const c_char,
    error: *const sys::GError,
    data: *mut c_void,
) -> sys::GBoolean {
    unsafe { settle(data, |page| page.load_ended_early(error)) };
    sys::TRUE
}

unsafe extern "C" fn on_page_process_ended(
    _: *mut sys::WebKitWebView,
    _: c_uint,
    data: *mut c_void,
) {
    unsafe { settle(data, |page| page.page_process_ended()) };
}

unsafe extern "C" fn on_address_changed(
    _: *mut sys::WebKitWebView,
    _: *mut c_void,
    data: *mut c_void,
) {
    unsafe { settle(data, |page| page.address_changed()) };
}

unsafe extern "C" fn on_buffer_rendered(
    _: *mut sys::WPEView,
    buffer: *mut sys::WPEBuffer,
    data: *mut c_void,
) {
    unsafe { settle(data, |page| page.buffer_rendered(buffer)) };
}

unsafe extern "C" fn on_script_message(
    _: *mut sys::WebKitUserContentManager,
    value: *mut sys::JSCValue,
    data: *mut c_void,
) {
    unsafe { settle(data, |page| page.script_message(value)) };
}

unsafe extern "C" fn on_mouse_target_changed(
    _: *mut sys::WebKitWebView,
    hit_test_result: *mut sys::WebKitHitTestResult,
    _: c_uint,
    data: *mut c_void,
) {
    unsafe { settle(data, |page| page.mouse_target_changed(hit_test_result)) };
}
