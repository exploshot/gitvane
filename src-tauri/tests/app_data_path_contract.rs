#[test]
fn daemon_and_gui_resolve_the_same_app_data_path() {
    let gui = include_str!("../src/main.rs");
    let daemon = include_str!("../../crates/daemon/src/main.rs");
    let gui_setup = gui.split("fn register_services(").nth(1).expect("GUI setup");
    let daemon_setup =
        daemon.split("async fn initialize_agent_runs(").nth(1).expect("daemon setup");
    let daemon_data = daemon
        .split("fn run_data_directory(")
        .nth(1)
        .and_then(|body| body.split("fn packaged_resource_directory()").next())
        .expect("daemon data directory");
    let resolution = "workspace_runtime::app_data::app_data_dir()";
    assert!(gui_setup.contains(&format!("{resolution}?")));
    assert!(daemon_setup.contains("run_data_directory(config_directory, owned)?"));
    assert!(daemon_data.contains(resolution));
    assert!(daemon_data.contains("runtime_data_directory(config_directory)"));
    assert!(!gui_setup.contains(".app_data_dir()"));
}

#[test]
fn agent_history_reads_resolve_the_shared_app_data_path() {
    let commands = include_str!("../src/agent_run_commands.rs");
    let detail = commands
        .split("pub async fn get_agent_run_detail(")
        .nth(1)
        .expect("detail command")
        .split("pub async fn get_model_pool_observability(")
        .next()
        .expect("detail body");
    let chunk = commands
        .split("pub async fn read_agent_artifact_chunk(")
        .nth(1)
        .expect("artifact command")
        .split("pub async fn get_model_provider_snapshot(")
        .next()
        .expect("artifact body");
    let resolution = "workspace_runtime::app_data::app_data_dir()";
    assert!(detail.contains(resolution));
    assert!(chunk.contains(resolution));
    assert!(!detail.contains(".app_data_dir()"));
    assert!(!chunk.contains(".app_data_dir()"));
}
