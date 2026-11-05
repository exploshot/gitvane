use std::fs;
use std::path::Path;

mod ipc_registration {
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/support/ipc_registration.rs"));
}

const MINIMUM_COMMAND_POPULATION: usize = 300;
const UNUSED_COMMANDS: [&str; 9] = [
    "stack_commands::delete_stack",
    "ipc::get_account_registry",
    "ipc::put_account_registry",
    "local_review_thread_commands::create_local_review_thread",
    "pull_request_commands::get_pull_request_details",
    "pull_request_inbox_commands::reorder_saved_pr_inbox_filters",
    "ipc::get_diff",
    "ipc::get_repository_configuration",
    "ipc::put_repository_configuration",
];

#[test]
fn commands_without_desktop_consumers_are_not_registered() {
    let registered = ipc_registration::registered_source_commands();
    assert!(registered.len() >= MINIMUM_COMMAND_POPULATION);
    for command in UNUSED_COMMANDS {
        let (module, name) = command.split_once("::").expect("module and command");
        assert!(
            !registered.iter().any(|registered| registered == name),
            "{command} remains registered"
        );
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
