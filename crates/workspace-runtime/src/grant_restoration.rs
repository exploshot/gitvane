use std::collections::HashMap;

use crate::dashboard::DashboardFailure;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryRestoration {
    Pending,
    Settled,
    Failed(DashboardFailure),
    TimedOut,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
enum Listing {
    Awaiting,
    Failed(DashboardFailure),
    #[default]
    Done,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GrantRestoration {
    listing: Listing,
    entries: HashMap<String, EntryRestoration>,
}

impl GrantRestoration {
    pub fn awaiting_listing() -> Self {
        Self { listing: Listing::Awaiting, entries: HashMap::new() }
    }

    pub fn listing_failed(failure: DashboardFailure) -> Self {
        Self { listing: Listing::Failed(failure), entries: HashMap::new() }
    }

    pub fn pending(paths: impl IntoIterator<Item = String>) -> Self {
        Self {
            listing: Listing::Done,
            entries: paths.into_iter().map(|path| (path, EntryRestoration::Pending)).collect(),
        }
    }

    pub fn settle(&mut self, path: String, outcome: EntryRestoration) {
        self.entries.insert(path, outcome);
    }

    pub fn status(&self, path: &str) -> EntryRestoration {
        match &self.listing {
            Listing::Awaiting => return EntryRestoration::Pending,
            Listing::Failed(failure) => return EntryRestoration::Failed(failure.clone()),
            Listing::Done => {}
        }
        if let Some(entry) = self.entries.get(path) {
            return entry.clone();
        }
        EntryRestoration::Settled
    }
}
