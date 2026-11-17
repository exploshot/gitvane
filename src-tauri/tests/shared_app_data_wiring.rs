const SHARED_RESOLUTION: &str = "workspace_runtime::app_data::app_data_dir()";
const RUN_DIRECTORY_SELECTION: &str = "workspace_runtime::app_data::run_data_directory(owned,";

#[test]
fn gui_resolves_the_shared_app_data_path_and_never_the_tauri_resolver() {
    let gui = include_str!("../src/main.rs");
    let gui_setup = gui.split("fn register_services(").nth(1).expect("GUI setup");
    assert!(gui_setup.contains(&format!("{SHARED_RESOLUTION}?")));
    assert!(!gui_setup.contains(".app_data_dir()"));
}

#[test]
fn daemon_selects_its_data_directory_only_through_the_shared_run_directory_function() {
    let daemon = include_str!("../../crates/daemon/src/main.rs");
    let setup = daemon
        .split("async fn initialize_agent_runs(")
        .nth(1)
        .expect("daemon setup")
        .split("initialize_run_services(")
        .next()
        .expect("daemon setup body");
    let selection = daemon
        .split("fn daemon_data_directory(")
        .nth(1)
        .expect("daemon data directory")
        .split("fn runtime_data_directory(")
        .next()
        .expect("daemon data directory body");
    assert!(setup.contains("daemon_data_directory(config_directory, owned)"));
    assert!(selection.contains(RUN_DIRECTORY_SELECTION));
    assert!(selection.contains("runtime_data_directory(config_directory)"));
    assert!(!selection.contains(SHARED_RESOLUTION));
    assert!(!setup.contains(SHARED_RESOLUTION));
    assert!(!setup.contains("if owned"));
}

#[test]
fn owned_and_local_data_directories_diverge_in_the_shared_function() {
    let owned = std::path::PathBuf::from("owned-runtime-sentinel");
    let selected = workspace_runtime::app_data::run_data_directory(true, || Ok(owned.clone()))
        .expect("owned selection");
    assert_eq!(selected, owned);
    let local = workspace_runtime::app_data::run_data_directory(false, || Ok(owned.clone()));
    match (local, workspace_runtime::app_data::app_data_dir()) {
        (Ok(local), Ok(shared)) => {
            assert_eq!(local, shared);
            assert_ne!(local, owned);
        }
        (Err(local), Err(shared)) => assert_eq!(local.to_string(), shared.to_string()),
        (local, shared) => panic!("local {local:?} diverges from shared {shared:?}"),
    }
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
    assert!(detail.contains(".detail("));
    assert!(chunk.contains(resolution));
    assert!(!detail.contains(".app_data_dir()"));
    assert!(!chunk.contains(".app_data_dir()"));
}
