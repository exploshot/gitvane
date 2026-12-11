use std::thread::sleep;
use std::time::Duration;

use git_engine::list_submodules;
use shared_errors::Error;
use shared_types::SubmoduleTruncation;

const EXPIRED_SCAN_DELAY: Duration = Duration::from_secs(11);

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
fn scan_deadline_yields_a_typed_truncation() {
    let checkpoint = || {
        sleep(EXPIRED_SCAN_DELAY);
        Ok(())
    };

    let result = list_submodules("", checkpoint);

    let listing = result.unwrap();
    assert_eq!(listing.truncation, Some(SubmoduleTruncation::MetadataBudgetExhausted));
    assert!(listing.entries.is_empty());
}
