use std::rc::Rc;
use std::time::{Duration, Instant};

pub const STARTUP_TARGET: &str = "gitvane::startup";
pub const FIRST_DASHBOARD_FRAME_EVENT: &str = "first_dashboard_frame_with_rows";
pub const FIRST_REPOSITORY_FRAME_EVENT: &str = "first_repository_frame_with_rows";
pub const REPOSITORY_REFS_LOADED_EVENT: &str = "repository_refs_loaded";
pub const REPOSITORY_FIRST_PAGE_EVENT: &str = "repository_first_page_applied";
pub const REPOSITORY_LOAD_SUBMITTED_EVENT: &str = "repository_load_submitted";
pub const REPOSITORY_LOAD_STARTED_EVENT: &str = "repository_load_started";
pub const REPOSITORY_PREVIEW_APPLIED_EVENT: &str = "repository_preview_applied";
pub const REPOSITORY_BRANCH_REFS_READ_EVENT: &str = "repository_branch_refs_read";
pub const REPOSITORY_SECONDARY_READS_EVENT: &str = "repository_secondary_reads_read";
pub const REPOSITORY_APPLY_LOAD_EVENT: &str = "repository_apply_load_started";
pub const REPOSITORY_PAGE_READ_EVENT: &str = "repository_page_read";
pub const GRAPH_PAGE_DONE_OPERATION: &str = "graph_page_done";
pub const REPOSITORY_RENDER_EVENT: &str = "repository_render";
pub const REPOSITORY_PAGE_RESULT_EVENT: &str = "repository_page_result";
pub const REPOSITORY_FIRST_RENDER_EVENT: &str = "repository_first_render";
pub const CONSTELLATION_LOAD_STARTED_EVENT: &str = "constellation_load_started";
pub const CONSTELLATION_FIRST_CARD_EVENT: &str = "constellation_first_card_applied";
const MILLIS_PER_SECOND: f64 = 1000.0;

#[derive(Clone, Copy)]
pub struct StartupClock {
    started: Instant,
}

impl StartupClock {
    pub fn start() -> Self {
        Self { started: Instant::now() }
    }

    pub fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn emit_read(&self, operation: &'static str) {
        tracing::event!(
            target: STARTUP_TARGET,
            tracing::Level::INFO,
            event = REPOSITORY_PAGE_READ_EVENT,
            operation,
            elapsed_ms = self.elapsed().as_secs_f64() * MILLIS_PER_SECOND
        );
    }

    pub fn emit_render(&self, render: Duration) {
        tracing::event!(
            target: STARTUP_TARGET,
            tracing::Level::INFO,
            event = REPOSITORY_RENDER_EVENT,
            elapsed_ms = self.elapsed().as_secs_f64() * MILLIS_PER_SECOND,
            render_ms = render.as_secs_f64() * MILLIS_PER_SECOND
        );
    }

    pub fn emit_cards(&self, event: &'static str, cards: usize) {
        tracing::event!(
            target: STARTUP_TARGET,
            tracing::Level::INFO,
            event,
            elapsed_ms = self.elapsed().as_secs_f64() * MILLIS_PER_SECOND,
            cards
        );
    }

    pub fn emit(&self, event: &'static str) {
        tracing::event!(
            target: STARTUP_TARGET,
            tracing::Level::INFO,
            event,
            elapsed_ms = self.elapsed().as_secs_f64() * MILLIS_PER_SECOND
        );
    }
}

pub type StartupSink = Rc<dyn Fn(Duration)>;

pub fn tracing_sink() -> StartupSink {
    Rc::new(|elapsed| {
        tracing::event!(
            target: STARTUP_TARGET,
            tracing::Level::INFO,
            event = FIRST_DASHBOARD_FRAME_EVENT,
            elapsed_ms = elapsed.as_secs_f64() * MILLIS_PER_SECOND
        );
    })
}

pub struct FirstFrameProbe {
    clock: StartupClock,
    sink: StartupSink,
    emitted: bool,
}

impl FirstFrameProbe {
    pub fn new(clock: StartupClock, sink: StartupSink) -> Self {
        Self { clock, sink, emitted: false }
    }

    pub fn rows_rendered(&mut self) {
        if self.emitted {
            return;
        }
        self.emitted = true;
        (self.sink)(self.clock.elapsed());
    }
}

pub struct RepositoryOpenProbe {
    clock: StartupClock,
    emitted: bool,
    marked: Vec<&'static str>,
    page_dispatches: u32,
    first_dispatch_ms: f64,
    last_dispatch_ms: f64,
}

impl RepositoryOpenProbe {
    pub fn start() -> Self {
        Self {
            clock: StartupClock::start(),
            emitted: false,
            marked: Vec::new(),
            page_dispatches: 0,
            first_dispatch_ms: 0.0,
            last_dispatch_ms: 0.0,
        }
    }

    pub fn mark(&mut self, event: &'static str) {
        if self.emitted || self.marked.contains(&event) {
            return;
        }
        self.marked.push(event);
        self.clock.emit(event);
    }

    pub fn page_dispatched(&mut self) {
        let elapsed_ms = self.clock.elapsed().as_secs_f64() * MILLIS_PER_SECOND;
        if self.page_dispatches == 0 {
            self.first_dispatch_ms = elapsed_ms;
        }
        self.last_dispatch_ms = elapsed_ms;
        self.page_dispatches += 1;
    }

    pub fn first_page_applied(&mut self) {
        if self.emitted || self.marked.contains(&REPOSITORY_FIRST_PAGE_EVENT) {
            return;
        }
        self.marked.push(REPOSITORY_FIRST_PAGE_EVENT);
        tracing::event!(
            target: STARTUP_TARGET,
            tracing::Level::INFO,
            event = REPOSITORY_FIRST_PAGE_EVENT,
            elapsed_ms = self.clock.elapsed().as_secs_f64() * MILLIS_PER_SECOND,
            page_dispatches = self.page_dispatches,
            first_dispatch_ms = self.first_dispatch_ms,
            last_dispatch_ms = self.last_dispatch_ms
        );
    }

    pub fn first_page_clock(&self) -> Option<StartupClock> {
        (!self.emitted && !self.marked.contains(&REPOSITORY_FIRST_PAGE_EVENT)).then_some(self.clock)
    }

    pub fn clock(&self) -> StartupClock {
        self.clock
    }

    pub fn rows_rendered(&mut self) {
        self.mark(FIRST_REPOSITORY_FRAME_EVENT);
        self.emitted = true;
    }
}
