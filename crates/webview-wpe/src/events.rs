use std::mem;

use webview_wire::PageEvent;

#[derive(Default)]
pub struct EventPacer {
    pending: Vec<PageEvent>,
    waiting: bool,
}

impl EventPacer {
    pub fn starts_interval(&mut self, event: PageEvent) -> bool {
        self.pending.retain(|known| {
            *known != event
                && !matches!((known, &event), (PageEvent::Routed { .. }, PageEvent::Routed { .. }))
        });
        self.pending.push(event);
        !mem::replace(&mut self.waiting, true)
    }

    pub fn take(&mut self) -> Vec<PageEvent> {
        mem::take(&mut self.pending)
    }

    pub fn needs_next_interval(&mut self) -> bool {
        self.waiting = !self.pending.is_empty();
        self.waiting
    }
}
