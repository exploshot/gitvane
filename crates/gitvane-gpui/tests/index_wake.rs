use std::collections::HashMap;
use std::time::Duration;

use gitvane_gpui::runtime::index_ready::{IndexSignal, IndexWake};
use tokio::runtime::Runtime;
use tokio::sync::watch;

const WOKEN_BUDGET: Duration = Duration::from_secs(5);
const IDLE_BUDGET: Duration = Duration::from_millis(50);
const OTHER_REPOSITORY: &str = "/other";

#[test]
fn a_waiting_view_wakes_when_another_repository_frees_the_workers() {
    let tokio = Runtime::new().expect("tokio runtime");
    let (changes, receiver) = watch::channel(HashMap::new());
    let mut wake = IndexWake::new(IndexSignal::Local(Some(receiver)));
    wake.mark();
    assert!(!tokio.block_on(wake.wait(IDLE_BUDGET)).expect("idle wait"));
    changes.send_modify(|generations| {
        generations.insert(OTHER_REPOSITORY.to_owned(), 1);
    });
    assert!(tokio.block_on(wake.wait(WOKEN_BUDGET)).expect("woken wait"));
}
