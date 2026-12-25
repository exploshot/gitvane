use gitvane_core::guarded_pull_request::linked_remote_name;
use gitvane_core::repository_provider_links::{
    RemoteRepositoryIdentitySnapshot, RepositoryLinkDiscovery,
};
use shared_errors::{Error, PullRequestStartRejection};

const HOST: &str = "github.com";
const PORT: u16 = 443;
const FULL_PATH: &str = "org/repository";

fn chosen(names: &[&str]) -> Result<String, Error> {
    let identities = names
        .iter()
        .map(|name| RemoteRepositoryIdentitySnapshot {
            remote_name: (*name).to_owned(),
            host: HOST.to_owned(),
            port: PORT,
            is_ssh: false,
            full_path: FULL_PATH.to_owned(),
        })
        .collect();
    let discovery = RepositoryLinkDiscovery {
        canonical_git_dir: String::new(),
        identities,
        failures: Vec::new(),
    };
    linked_remote_name(&discovery, (HOST, PORT, FULL_PATH), None)
}

#[test]
fn origin_wins_among_remotes_of_one_repository_and_without_it_the_choice_is_refused() {
    assert_eq!(chosen(&["backup", "origin"]).expect("origin"), "origin");
    assert_eq!(chosen(&["backup", "backup"]).expect("one remote"), "backup");
    assert!(matches!(
        chosen(&["backup", "mirror"]),
        Err(Error::PullRequestStart { reason: PullRequestStartRejection::RemoteAmbiguous })
    ));
}
