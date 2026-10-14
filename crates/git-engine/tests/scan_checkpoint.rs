use std::thread::sleep;
use std::time::Duration;

use git_engine::list_submodules;
use shared_errors::Error;

const EXPIRED_SCAN_DELAY: Duration = Duration::from_secs(11);
const SUBMODULE_SCAN_TIMEOUT_REASON: &str = "submodule scan exceeded its time budget";

#[test]
fn cancellation_precedes_an_expired_scan_deadline() {
    let checkpoint = || {
        sleep(EXPIRED_SCAN_DELAY);
        Err(Error::Validation { reason: "cancelled".to_string() })
    };

    let result = list_submodules("", checkpoint);

    assert!(matches!(result, Err(Error::Validation { reason }) if reason == "cancelled"));
}

#[test]
fn scan_deadline_preserves_its_timeout_reason() {
    let checkpoint = || {
        sleep(EXPIRED_SCAN_DELAY);
        Ok(())
    };

    let result = list_submodules("", checkpoint);

    assert!(
        matches!(result, Err(Error::Validation { reason }) if reason == SUBMODULE_SCAN_TIMEOUT_REASON)
    );
}
