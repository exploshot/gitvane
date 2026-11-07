use std::rc::Rc;
use std::time::{Duration, Instant};

pub const STARTUP_TARGET: &str = "gitvane::startup";
pub const FIRST_DASHBOARD_FRAME_EVENT: &str = "first_dashboard_frame_with_rows";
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

    pub fn rows_rendered(&mut self) -> bool {
        if self.emitted {
            return false;
        }
        self.emitted = true;
        (self.sink)(self.clock.elapsed());
        true
    }
}
