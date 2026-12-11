#[test]
fn now_returns_unix_milliseconds() {
    let timestamp = workspace_runtime::unix_millis::now().expect("system clock timestamp");
    assert!(timestamp > 0);
}
