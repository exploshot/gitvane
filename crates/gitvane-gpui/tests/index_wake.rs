use std::collections::HashMap;
use std::time::Duration;

use gitvane_gpui::runtime::index_ready::{IndexSignal, IndexWake};
use tokio::runtime::Runtime;
use tokio::sync::watch;

const WOKEN_BUDGET: Duration = Duration::from_secs(5);
const IDLE_BUDGET: Duration = Duration::from_millis(50);
const OTHER_REPOSITORY: &str = "/other";

#[test]
fn a_symlinked_view_path_wakes_only_for_its_own_repository() {
    let root = tempfile::tempdir().expect("root");
    let repository = root.path().join("repository");
    std::fs::create_dir(&repository).expect("repository");
    let link = root.path().join("link");
    std::os::unix::fs::symlink(&repository, &link).expect("link");
    let canonical = repository.canonicalize().expect("canonical");
    let canonical = canonical.to_str().expect("utf8").to_owned();
    let tokio = Runtime::new().expect("tokio runtime");
    let (changes, receiver) = watch::channel(HashMap::new());
    let mut wake = IndexWake::new(IndexSignal::Local(Some(receiver)), &link).expect("wake");
    wake.mark();
    changes.send_modify(|generations| {
        generations.insert(OTHER_REPOSITORY.to_owned(), 1);
    });
    assert!(!tokio.block_on(wake.wait(IDLE_BUDGET)).expect("idle wait"));
    changes.send_modify(|generations| {
        generations.insert(canonical, 1);
    });
    assert!(tokio.block_on(wake.wait(WOKEN_BUDGET)).expect("woken wait"));
}
