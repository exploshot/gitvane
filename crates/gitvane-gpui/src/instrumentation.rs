use std::rc::Rc;
use std::time::{Duration, Instant};

pub const STARTUP_TARGET: &str = "gitvane::startup";
pub const FIRST_DASHBOARD_FRAME_EVENT: &str = "first_dashboard_frame_with_rows";
pub const FIRST_REPOSITORY_FRAME_EVENT: &str = "first_repository_frame_with_rows";
pub const REPOSITORY_REFS_LOADED_EVENT: &str = "repository_refs_loaded";
pub const REPOSITORY_FIRST_PAGE_EVENT: &str = "repository_first_page_applied";
pub const REPOSITORY_FIRST_RENDER_EVENT: &str = "repository_first_render";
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
}

impl RepositoryOpenProbe {
    pub fn start() -> Self {
        Self { clock: StartupClock::start(), emitted: false, marked: Vec::new() }
    }

    pub fn mark(&mut self, event: &'static str) {
        if self.emitted || self.marked.contains(&event) {
            return;
        }
        self.marked.push(event);
        tracing::event!(
            target: STARTUP_TARGET,
            tracing::Level::INFO,
            event,
            elapsed_ms = self.clock.elapsed().as_secs_f64() * MILLIS_PER_SECOND
        );
    }

    pub fn rows_rendered(&mut self) {
        self.mark(FIRST_REPOSITORY_FRAME_EVENT);
        self.emitted = true;
    }
}
