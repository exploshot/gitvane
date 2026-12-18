use gitvane_core::repository_provider_links::repository_link_discovery;

const ORIGIN: &str = "origin";
const CONFIGURED_URL: &str = "https://github.com/exploshot/gitvane.git";
const GITHUB_PREFIX: &str = "https://github.com/";
const REWRITE_KEY: &str = "url.https://mirror.internal.test/proxy/.insteadOf";
const EXPECTED_HOST: &str = "github.com";
const EXPECTED_PATH: &str = "exploshot/gitvane";
const EXPECTED_IDENTITIES: usize = 2;

#[test]
fn a_remote_rewritten_by_insteadof_still_yields_the_configured_provider_identity() {
    let directory = tempfile::tempdir().expect("directory");
    let repository = git2::Repository::init(directory.path()).expect("repository");
    repository.remote(ORIGIN, CONFIGURED_URL).expect("remote");
    repository.config().expect("config").set_str(REWRITE_KEY, GITHUB_PREFIX).expect("rewrite");
    let git_dir = repository.path().to_path_buf();

    let discovery = repository_link_discovery(directory.path(), &git_dir).expect("discovery");

    assert_eq!(discovery.identities.len(), EXPECTED_IDENTITIES);
    assert!(discovery.identities.iter().all(|identity| identity.remote_name == ORIGIN));
    let configured = discovery
        .identities
        .iter()
        .filter(|identity| {
            identity.host == EXPECTED_HOST && identity.full_path.eq_ignore_ascii_case(EXPECTED_PATH)
        })
        .count();
    assert_eq!(configured, 1);
}
