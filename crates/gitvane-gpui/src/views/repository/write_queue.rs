pub(super) struct WriteQueue<T> {
    running: bool,
    pending: Option<T>,
}

impl<T> Default for WriteQueue<T> {
    fn default() -> Self {
        Self { running: false, pending: None }
    }
}

impl<T> WriteQueue<T> {
    pub(super) fn submit(&mut self, write: T) -> Option<T> {
        if self.running {
            self.pending = Some(write);
            return None;
        }
        self.running = true;
        Some(write)
    }

    pub(super) fn next(&mut self) -> Option<T> {
        let next = self.pending.take();
        self.running = next.is_some();
        next
    }
}
