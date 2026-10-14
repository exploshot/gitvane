use clap::Parser;
use gitvane_cli::commands::layer::LayerCommand;
use gitvane_cli::{Cli, Command};
use serde_json::Value;

use crate::common::{assert_failure, gv_in};

const PINNED_FLAKE_REF: &str = "nixpkgs#ripgrep";

#[test]
fn user_layer_build_sources_parse_exclusively() {
    let packages =
        Cli::try_parse_from(["gv", "layer", "build", "dev-tools", "--packages", "ripgrep", "fd"])
            .expect("packages");
    assert!(matches!(
        packages.command,
        Command::Layer {
            command: LayerCommand::Build { name, packages, flake_ref: None }
        } if name == "dev-tools" && packages == ["ripgrep", "fd"]
    ));
    let flake =
        Cli::try_parse_from(["gv", "layer", "build", "dev-tools", "--flake-ref", PINNED_FLAKE_REF])
            .expect("flake");
    assert!(matches!(
        flake.command,
        Command::Layer {
            command: LayerCommand::Build { name, packages, flake_ref: Some(reference) }
        } if name == "dev-tools" && packages.is_empty() && reference == PINNED_FLAKE_REF
    ));
    assert!(Cli::try_parse_from(["gv", "layer", "build", "dev-tools"]).is_err());
    assert!(
        Cli::try_parse_from([
            "gv",
            "layer",
            "build",
            "dev-tools",
            "--packages",
            "ripgrep",
            "--flake-ref",
            PINNED_FLAKE_REF,
        ])
        .is_err()
    );
}

#[test]
fn user_layer_management_verbs_parse() {
    assert!(Cli::try_parse_from(["gv", "layer", "user-status"]).is_ok());
    assert!(Cli::try_parse_from(["gv", "layer", "activate", "dev-tools"]).is_ok());
    assert!(Cli::try_parse_from(["gv", "layer", "remove", "dev-tools"]).is_ok());
    assert!(Cli::try_parse_from(["gv", "layer", "user-remove", "base"]).is_ok());
}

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
