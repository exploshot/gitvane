use std::collections::VecDeque;
use std::sync::{Condvar, Mutex};

pub(crate) enum LaneRefusal {
    Saturated { queued: u32, capacity: u32 },
    Closed,
}

struct LaneState<T, const LANES: usize> {
    lanes: [VecDeque<T>; LANES],
    closed: bool,
}

pub(crate) struct LaneQueue<T, const LANES: usize> {
    state: Mutex<LaneState<T, LANES>>,
    ready: Condvar,
    capacities: [u32; LANES],
}

impl<T, const LANES: usize> LaneQueue<T, LANES> {
    pub(crate) fn new(capacities: [u32; LANES]) -> Self {
        Self {
            state: Mutex::new(LaneState {
                lanes: std::array::from_fn(|_| VecDeque::new()),
                closed: false,
            }),
            ready: Condvar::new(),
            capacities,
        }
    }

    pub(crate) fn push(&self, lane: usize, item: T) -> Result<(), LaneRefusal> {
        let Ok(mut state) = self.state.lock() else {
            return Err(LaneRefusal::Closed);
        };
        if state.closed {
            return Err(LaneRefusal::Closed);
        }
        let capacity = self.capacities[lane];
        let queued = u32::try_from(state.lanes[lane].len()).map_err(|_| LaneRefusal::Closed)?;
        if queued >= capacity {
            return Err(LaneRefusal::Saturated { queued, capacity });
        }
        state.lanes[lane].push_back(item);
        self.ready.notify_one();
        Ok(())
    }

    pub(crate) fn pop(&self) -> Option<T> {
        let mut state = self.state.lock().ok()?;
        loop {
            if let Some(item) = state.lanes.iter_mut().find_map(VecDeque::pop_front) {
                return Some(item);
            }
            if state.closed {
                return None;
            }
            state = self.ready.wait(state).ok()?;
        }
    }

    pub(crate) fn close(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.closed = true;
        }
        self.ready.notify_all();
    }
}
