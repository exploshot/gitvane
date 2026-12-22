use serde_json::Value;
use std::process::Command;

#[test]
fn remote_bus_request_refuses_instead_of_reading_local_inbox() {
    let directory = tempfile::tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "--remote",
            "unavailable-runtime",
            "--grant",
            "remote-repository",
            "--json",
            "agent",
            "bus",
            "inbox",
        ])
        .env("GITVANE_DATA_DIR", directory.path())
        .output()
        .unwrap();
    assert!(!output.status.success());
    let reply: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(reply["status"], "failure");
    assert_eq!(reply["code"], "validation");
    assert!(reply["message"].as_str().unwrap().contains("local session"));
    assert!(!store::durable_engine_path(directory.path()).exists());
}
