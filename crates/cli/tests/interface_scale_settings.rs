use std::path::Path;
use std::process::Command;

fn run(data: &Path, args: &[&str]) -> serde_json::Value {
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(args)
        .arg("--json")
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data)
        .output()
        .expect("gv settings response");
    assert!(output.stderr.is_empty(), "{}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).expect("JSON response")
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

#[test]
fn gv_rejects_out_of_bounds_and_off_step_scale_without_writing() {
    let data = tempfile::tempdir().expect("data directory");
    let key = "app.appearance.scalePercent";
    let saved = run(data.path(), &["settings", "set", key, "120"]);
    assert_eq!(saved["status"], "success", "{saved}");
    for value in ["70", "85", "210", "invalid"] {
        let rejected = run(data.path(), &["settings", "set", key, value]);
        assert_eq!(rejected["status"], "failure", "{rejected}");
        assert_eq!(rejected["code"], "validation", "{rejected}");
    }
    let loaded = run(data.path(), &["settings", "get", key]);
    assert_eq!(loaded["result"], 120);
}
