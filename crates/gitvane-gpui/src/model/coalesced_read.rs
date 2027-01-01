#[derive(Debug, Default)]
pub struct CoalescedRead {
    loading: bool,
    queued: bool,
    outdated: bool,
}

impl CoalescedRead {
    pub fn request(&mut self) -> bool {
        if self.loading {
            self.outdated |= !self.queued;
            return false;
        }
        self.loading = true;
        self.queued = true;
        true
    }

    pub fn start(&mut self) {
        self.queued = false;
    }

    pub fn finish(&mut self) -> bool {
        self.loading = false;
        std::mem::take(&mut self.outdated)
    }
}
