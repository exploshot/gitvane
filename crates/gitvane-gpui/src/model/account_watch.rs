use std::collections::HashMap;
use std::hash::Hash;
use std::time::{Duration, Instant};

pub const WATCH_REFRESH_WINDOW: Duration = Duration::from_secs(10);

pub struct RefreshWindows<K>(HashMap<K, Window>);

struct Window {
    until: Instant,
    pending: bool,
}

impl<K> Default for RefreshWindows<K> {
    fn default() -> Self {
        Self(HashMap::new())
    }
}

impl<K: Clone + Eq + Hash> RefreshWindows<K> {
    pub fn hint(&mut self, repository: K, now: Instant) -> bool {
        self.0.retain(|_, window| window.pending || now < window.until);
        if let Some(window) = self.0.get_mut(&repository) {
            if now < window.until {
                window.pending = true;
                return false;
            }
            window.until = now + WATCH_REFRESH_WINDOW;
            window.pending = false;
        } else {
            self.0.insert(repository, Window { until: now + WATCH_REFRESH_WINDOW, pending: false });
        }
        true
    }

    pub fn defer(&mut self, repository: K, now: Instant) {
        self.0.insert(repository, Window { until: now + WATCH_REFRESH_WINDOW, pending: true });
    }

    pub fn next_deadline(&self) -> Option<Instant> {
        self.0.values().filter(|window| window.pending).map(|window| window.until).min()
    }

    pub fn due(&mut self, now: Instant) -> Vec<K> {
        let mut due = Vec::new();
        self.0.retain(|repository, window| {
            if now < window.until {
                return true;
            }
            if !window.pending {
                return false;
            }
            window.pending = false;
            window.until = now + WATCH_REFRESH_WINDOW;
            due.push(repository.clone());
            true
        });
        due
    }
}
