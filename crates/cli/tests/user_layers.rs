use serde_json::Value;

use crate::common::{assert_failure, gv_in};

#[test]
fn missing_builder_pin_is_a_typed_gv_unavailable_result() {
    let fixture = crate::common::repository();
    let output =
        gv_in(&fixture.path, ["layer", "build", "tools", "--packages", "ripgrep", "--json"]);
    assert_eq!(output.status.code(), Some(9));
    let json: Value = serde_json::from_slice(&output.stdout).expect("response");
    assert_failure(&json, "microvm_guest_layer_unavailable", "unavailable");
}

#[test]
fn user_layer_commands_route_through_requested_daemon() {
    let fixture = crate::common::repository();
    let missing = fixture.temp.path().join("missing-user-layer-owner");
    let missing = missing.to_str().expect("daemon path");
    assert_daemon_route(&fixture.path, missing, &["layer", "user-status"]);
    assert_daemon_route(
        &fixture.path,
        missing,
        &["layer", "build", "dev-tools", "--packages", "ripgrep"],
    );
    assert_daemon_route(&fixture.path, missing, &["layer", "activate", "dev-tools"]);
    assert_daemon_route(&fixture.path, missing, &["layer", "remove", "dev-tools"]);
}

fn assert_daemon_route(repository: &std::path::Path, missing: &str, command: &[&str]) {
    let output = gv_in(
        repository,
        ["--daemon", missing].into_iter().chain(command.iter().copied()).chain(["--json"]),
    );
    assert_eq!(output.status.code(), Some(9));
    let json: Value = serde_json::from_slice(&output.stdout).expect("response");
    assert_failure(&json, "process_state_unavailable", "unavailable");
}
