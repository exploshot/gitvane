use std::collections::HashSet;
use std::sync::{Arc, Weak};

use workspace_runtime::recent_repositories::RemoteRecentLocation;

#[derive(Default)]
pub struct UnreachableRecents {
    entries: Vec<(Weak<()>, RemoteRecentLocation)>,
}

impl UnreachableRecents {
    pub fn locations(&self, owner: &Arc<()>) -> HashSet<RemoteRecentLocation> {
        self.entries
            .iter()
            .filter(|(known_owner, _)| {
                known_owner.upgrade().is_some_and(|identity| Arc::ptr_eq(&identity, owner))
            })
            .map(|(_, location)| location.clone())
            .collect()
    }

    pub fn remember(
        &mut self,
        owner: &Arc<()>,
        location: RemoteRecentLocation,
        live: &HashSet<RemoteRecentLocation>,
    ) {
        self.forget(owner, &location);
        if !live.contains(&location) {
            self.entries.push((Arc::downgrade(owner), location));
        }
    }

    pub fn forget(&mut self, owner: &Arc<()>, location: &RemoteRecentLocation) {
        let owner = Arc::downgrade(owner);
        self.entries.retain(|(known_owner, known)| {
            known_owner.strong_count() > 0 && (!known_owner.ptr_eq(&owner) || known != location)
        });
    }
}
