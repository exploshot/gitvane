const MAIN_SOURCE: &str = include_str!("../src/main.rs");
const DIALOG_CALLBACK_START: &str = ".show(move |force_quit| {";
const DIALOG_CALLBACK_END: &str = "\n                            });";
const DECLINE_BRANCH_START: &str = "} else {";

#[test]
fn declining_force_quit_keeps_waiting_for_git_shutdown() {
    let callback = MAIN_SOURCE
        .split_once(DIALOG_CALLBACK_START)
        .map(|(_, callback)| callback)
        .and_then(|callback| callback.split_once(DIALOG_CALLBACK_END))
        .map(|(callback, _)| callback);
    assert!(callback.is_some());
    let callback = callback.unwrap();
    let decline = callback.split_once(DECLINE_BRANCH_START).map(|(_, decline)| decline);
    assert!(decline.is_some());
    let decline = decline.unwrap();
    assert!(!decline.contains("dialog_app.exit("));
    assert!(decline.contains("shutdown_jobs_and_drain().await"));
}
