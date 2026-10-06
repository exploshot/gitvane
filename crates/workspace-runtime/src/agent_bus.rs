use serde::Serialize;
use specta::Type;
use tokio::sync::watch;

pub const OVERLAP_GENERATION_CHANGED_EVENT: &str = "worktree-overlap-generation-changed";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct OverlapGenerationChanged {
    pub repo_path: String,
    pub generation: String,
}

pub struct BusService {
    overlap_changes: watch::Sender<Option<OverlapGenerationChanged>>,
}

impl Default for BusService {
    fn default() -> Self {
        let (overlap_changes, _) = watch::channel(None);
        Self { overlap_changes }
    }
}

impl BusService {
    pub fn publish_overlap(&self, event: OverlapGenerationChanged) {
        self.overlap_changes.send_replace(Some(event));
    }

    pub fn subscribe_overlaps(&self) -> watch::Receiver<Option<OverlapGenerationChanged>> {
        self.overlap_changes.subscribe()
    }
}
