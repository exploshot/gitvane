#![cfg(unix)]

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use git_engine::{CredentialSource, MissingCredentialSource, RepositoryCredentials};
use shared_types::remote_clone::{
    CloneCredentialMode, CloneDepthMode, CloneDestination, CloneUrl, RemoteCloneRequest,
};

const FIXTURE_URL: &str = "https://fixture.example.test/srv/repo.git";

pub struct NoStoredCredentials;

impl RepositoryCredentials for NoStoredCredentials {
    fn for_repository(&self, _: &Path, _: Arc<AtomicBool>) -> Arc<dyn CredentialSource> {
        Arc::new(MissingCredentialSource)
    }
}

pub fn request(destination: &Path) -> RemoteCloneRequest {
    request_from(FIXTURE_URL, destination)
}

pub fn request_from(url: &str, destination: &Path) -> RemoteCloneRequest {
    RemoteCloneRequest::new(
        CloneUrl::try_from(url.to_owned()).unwrap(),
        CloneDestination::try_from(destination.to_str().unwrap().to_owned()).unwrap(),
        CloneCredentialMode::HostCredentials,
        CloneDepthMode::Full,
    )
    .unwrap()
}
