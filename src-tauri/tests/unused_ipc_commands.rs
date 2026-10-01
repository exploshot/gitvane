use std::fs;
use std::path::Path;

const UNUSED_COMMANDS: [&str; 14] = [
    "stack_commands::create_stack",
    "stack_commands::update_stack",
    "stack_commands::delete_stack",
    "ipc::get_account_registry",
    "ipc::put_account_registry",
    "local_check_commands::list_local_check_definitions",
    "local_check_commands::put_local_check_definition",
    "local_check_commands::remove_local_check_definition",
    "local_review_thread_commands::create_local_review_thread",
    "pull_request_commands::get_pull_request_details",
    "pull_request_inbox_commands::reorder_saved_pr_inbox_filters",
    "ipc::get_diff",
    "ipc::get_repository_configuration",
    "ipc::put_repository_configuration",
];

#[test]
fn commands_without_desktop_consumers_are_not_registered() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/lib.rs");
    let source = fs::read_to_string(path).expect("read IPC command registry");
    assert_eq!(UNUSED_COMMANDS.len(), 14);
    for command in UNUSED_COMMANDS {
        assert!(
            !source.contains(&format!("            {command},")),
            "{command} remains registered"
        );
        let (module, name) = command.split_once("::").expect("module and command");
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("src").join(if module == "ipc" {
            "ipc/mod.rs".to_owned()
        } else {
            format!("{module}.rs")
        });
        if path.exists() {
            let implementation = fs::read_to_string(path).expect("read command implementation");
            assert!(
                !implementation.contains(&format!("pub async fn {name}(")),
                "{command} retains a command wrapper"
            );
        }
    }
}
