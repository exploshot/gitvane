use gitvane_core::review_checkout::base_remote;
use shared_types::RemoteEntry;

const BASE: &str = "https://forge.example/owner/project";

fn remote(name: &str, url: &str) -> RemoteEntry {
    RemoteEntry { name: name.to_owned(), sanitized_url: url.to_owned(), for_pull_request: false }
}

#[test]
fn a_clone_of_a_fork_fetches_from_the_remote_of_the_base_repository() {
    let remotes = [
        remote("origin", "https://forge.example/ada/project.git"),
        remote("upstream", "forge.example:owner/project.git"),
    ];

    assert_eq!(base_remote(&remotes, BASE), Some("upstream"));
    assert_eq!(base_remote(&remotes[..1], BASE), None);
}
