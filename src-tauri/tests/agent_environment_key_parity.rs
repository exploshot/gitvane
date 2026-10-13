#[test]
fn gui_and_cli_status_and_rebuild_use_the_shared_final_runtime_key() {
    let gui = include_str!("../src/agent_run_commands.rs");
    let cli = include_str!("../../crates/cli/src/commands/agent.rs");
    let shared = include_str!("../../crates/workspace-runtime/src/agent_environment.rs");
    let call = "workspace_runtime::agent_environment::runtime_environment_plan(";
    assert_eq!(gui.matches(call).count(), 1);
    assert_eq!(cli.matches(call).count(), 1);
    assert_eq!(shared.matches(".with_guest_artifacts(").count(), 1);
    assert_eq!(gui.matches("cache.contains(&plan.snapshot_key)").count(), 1);
    assert_eq!(cli.matches("cache.contains(&plan.snapshot_key)").count(), 1);
    assert_eq!(gui.matches("cache.rebuild(&plan.snapshot_key)").count(), 1);
    assert_eq!(cli.matches("cache.rebuild(&plan.snapshot_key)").count(), 1);
}
