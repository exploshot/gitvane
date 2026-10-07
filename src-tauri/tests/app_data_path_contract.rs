#[test]
fn daemon_and_gui_resolve_the_same_app_data_path() {
    let gui = include_str!("../src/main.rs");
    let daemon = include_str!("../../crates/daemon/src/main.rs");
    let gui_setup = gui.split("fn register_services(").nth(1).expect("GUI setup");
    let daemon_setup =
        daemon.split("async fn initialize_agent_runs(").nth(1).expect("daemon setup");
    let resolution = "workspace_runtime::app_data::app_data_dir()?";
    assert!(gui_setup.contains(resolution));
    assert!(daemon_setup.contains(resolution));
    assert!(!gui_setup.contains(".app_data_dir()"));
}
