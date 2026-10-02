use super::*;

const CALLBACK: &str = "gitvane://oauth/callback?state=state&code=code";

#[test]
fn deep_link_callback_admission_bounds_size_and_in_flight_work() {
    let capacity = Arc::new(Semaphore::new(MAX_IN_FLIGHT_OAUTH_CALLBACKS));
    let oversized = "x".repeat(providers::oauth::code::MAX_CALLBACK_BYTES + 1);
    assert!(matches!(
        admit_oauth_callback(&oversized, &capacity),
        Err(shared_errors::Error::Validation { reason }) if reason == OAUTH_CALLBACK_TOO_LARGE
    ));
    assert_eq!(capacity.available_permits(), MAX_IN_FLIGHT_OAUTH_CALLBACKS);

    let permits: Vec<_> = (0..MAX_IN_FLIGHT_OAUTH_CALLBACKS)
        .map(|_| admit_oauth_callback(CALLBACK, &capacity).unwrap())
        .collect();
    assert!(permits.len() >= 2);
    assert_eq!(capacity.available_permits(), 0);
    assert!(matches!(
        admit_oauth_callback(CALLBACK, &capacity),
        Err(shared_errors::Error::Validation { reason })
            if reason == OAUTH_CALLBACK_CAPACITY_EXHAUSTED
    ));

    drop(permits);
    let permit = admit_oauth_callback(CALLBACK, &capacity).unwrap();
    assert_eq!(capacity.available_permits(), MAX_IN_FLIGHT_OAUTH_CALLBACKS - 1);
    drop(permit);
    assert_eq!(capacity.available_permits(), MAX_IN_FLIGHT_OAUTH_CALLBACKS);
}
