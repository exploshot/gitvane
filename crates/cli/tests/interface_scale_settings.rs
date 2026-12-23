use std::path::Path;

fn run(data: &Path, args: &[&str]) -> serde_json::Value {
    crate::common::json_command(data, args).1
}

#[test]
fn gv_reads_and_persists_interface_scale_through_app_settings() {
    let data = tempfile::tempdir().expect("data directory");
    let key = "app.appearance.scalePercent";
    let initial = run(data.path(), &["settings", "get", key]);
    assert_eq!(initial["status"], "success");
    assert_eq!(initial["result"], shared_types::durable::DEFAULT_INTERFACE_SCALE_PERCENT);
    let saved = run(data.path(), &["settings", "set", key, "150"]);
    assert_eq!(saved["status"], "success", "{saved}");
    assert_eq!(saved["result"]["app"]["appearance"]["scalePercent"], 150);
    let loaded = run(data.path(), &["settings", "get", key]);
    assert_eq!(loaded["result"], 150);
    let reset = run(data.path(), &["settings", "set", key, "default"]);
    assert_eq!(reset["result"]["app"]["appearance"]["scalePercent"], 100);
}
