use super::PillCardBody;

#[derive(Debug, Default)]
pub struct IssuePill {
    generation: u64,
    loaded: Option<(String, PillCardBody)>,
}

impl IssuePill {
    pub fn begin(&mut self) -> u64 {
        self.clear();
        self.generation
    }

    pub fn clear(&mut self) {
        self.generation += 1;
        self.loaded = None;
    }

    pub fn is_current(&self, generation: u64) -> bool {
        self.generation == generation
    }

    pub fn resolve(&mut self, generation: u64, key: String, body: PillCardBody) -> bool {
        let current = self.is_current(generation);
        if current {
            self.loaded = Some((key, body));
        }
        current
    }

    pub fn ready(&self, key: &str) -> Option<PillCardBody> {
        let (loaded, body) = self.loaded.as_ref()?;
        (loaded == key).then(|| body.clone())
    }
}
