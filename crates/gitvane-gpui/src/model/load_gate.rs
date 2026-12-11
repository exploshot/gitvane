use shared_types::AgentRunId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Begin {
    First,
    Refresh,
    Deferred,
}

#[derive(Debug)]
pub struct PanelGate<T, K = AgentRunId> {
    value: Option<T>,
    failed: bool,
    loading: Option<K>,
    again: bool,
}

impl<T, K> Default for PanelGate<T, K> {
    fn default() -> Self {
        Self { value: None, failed: false, loading: None, again: false }
    }
}

impl<T, K: PartialEq> PanelGate<T, K> {
    pub fn begin(&mut self, key: K) -> Begin {
        if self.loading.is_some() {
            self.again = true;
            return Begin::Deferred;
        }
        self.loading = Some(key);
        if self.value.is_none() && !self.failed { Begin::First } else { Begin::Refresh }
    }

    pub fn fail(&mut self, current: Option<K>) {
        self.again = false;
        if self.loading.take() == current && self.value.is_none() {
            self.failed = true;
        }
    }

    pub fn apply(&mut self, current: Option<K>, key: K, value: T) -> bool {
        self.loading = None;
        if current == Some(key) {
            self.value = Some(value);
            self.failed = false;
        }
        std::mem::take(&mut self.again)
    }

    pub fn reset(&mut self) {
        self.value = None;
        self.failed = false;
    }

    pub fn loading(&self) -> bool {
        self.loading.is_some()
    }

    pub fn failed(&self) -> bool {
        self.failed
    }

    pub fn ready(&self) -> Option<&T> {
        self.value.as_ref()
    }
}

impl<T> PanelGate<T, ()> {
    pub fn start(&mut self) -> Begin {
        self.begin(())
    }

    pub fn finish(&mut self, value: T) {
        self.apply(Some(()), (), value);
    }

    pub fn abort(&mut self) {
        self.fail(Some(()));
    }
}
