use serde_json::Value;

use crate::common::{assert_failure, gv_in};

#[test]
fn layer_build_outside_a_package_is_refused_as_not_packaged() {
    let fixture = crate::common::repository();
    let output =
        gv_in(&fixture.path, ["layer", "build", "tools", "--packages", "ripgrep", "--json"]);
    assert_eq!(output.status.code(), Some(4));
    let json: Value = serde_json::from_slice(&output.stdout).expect("response");
    assert_failure(&json, "microvm_refused", "refused");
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
