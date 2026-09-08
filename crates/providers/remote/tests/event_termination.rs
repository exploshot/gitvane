#![cfg(unix)]
use providers_remote::invalidation_channel;

#[test]
fn receiver_teardown_is_normal_closure_and_cannot_overwrite_a_prior_resync() {
    let (normal, receiver) = invalidation_channel();
    drop(receiver);
    assert!(normal.closure_requested());
    normal.discontinue();
    assert!(normal.closure_requested());
    let (failed, receiver) = invalidation_channel();
    failed.discontinue();
    drop(receiver);
    assert!(!failed.closure_requested());
    failed.close();
    assert!(!failed.closure_requested());
}

#[test]
fn session_closure_wins_before_a_later_channel_failure() {
    let (sink, _receiver) = invalidation_channel();
    sink.close();
    sink.discontinue();
    assert!(sink.closure_requested());
}
