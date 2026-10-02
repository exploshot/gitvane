use std::{io::Read, net::TcpListener, thread};

use git2::Repository;

const REMOTE_NAME: &str = "origin";
const REMOTE_URL_PREFIX: &str = "http://";
const REMOTE_URL_SUFFIX: &str = "/repository.git";
const HTTP_PROXY_CONFIG_KEY: &str = "http.proxy";
const DISABLED_PROXY: &str = "";
const EXPECTED_TIMEOUT_MILLISECONDS: u64 = 30_000;

#[test]
fn remote_show_kills_and_reaps_a_stalled_network_subprocess() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || -> std::io::Result<()> {
        let (mut stream, _) = listener.accept()?;
        let mut request = [0; 4096];
        while stream.read(&mut request)? > 0 {}
        Ok(())
    });
    let directory = tempfile::tempdir().unwrap();
    let repository = Repository::init(directory.path()).unwrap();
    let remote_url = format!("{REMOTE_URL_PREFIX}{address}{REMOTE_URL_SUFFIX}");
    repository.remote(REMOTE_NAME, &remote_url).unwrap();
    repository.config().unwrap().set_str(HTTP_PROXY_CONFIG_KEY, DISABLED_PROXY).unwrap();

    let result = git_engine::show_remote(
        directory.path().to_str().unwrap(),
        REMOTE_NAME,
        git_engine::GitEnvironmentPolicy::ScrubInherited,
    );

    assert!(matches!(
        result,
        Err(shared_errors::Error::GitSubprocessTimeout {
            operation: "remote_show",
            timeout_milliseconds: EXPECTED_TIMEOUT_MILLISECONDS
        })
    ));
    server.join().unwrap().unwrap();
}
