use std::cell::RefCell;

use git_engine::publish_team_document;
use git2::Repository;
use shared_errors::{Error, Result, TeamDocumentRejection};
use shared_types::MAX_TEAM_DOCUMENT_BYTES;
use team_docs::{DeviceKey, KeyVault, SignedUpdate};

use crate::common::scratch_repo_path;

const DOCUMENT: &str = "review-graph";
const PEER: &str = "peer-a";
const FIXTURE: &str = "team_document_size_cap";

#[derive(Default)]
struct MemoryVault(RefCell<Option<Vec<u8>>>);

impl KeyVault for MemoryVault {
    fn read(&self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.borrow().clone())
    }

    fn write(&self, secret: &[u8]) -> Result<()> {
        *self.0.borrow_mut() = Some(secret.to_vec());
        Ok(())
    }
}

fn rejection_of<T>(outcome: Result<T>) -> Option<TeamDocumentRejection> {
    match outcome {
        Err(Error::TeamDocument { reason }) => Some(reason),
        _ => None,
    }
}

#[test]
fn a_payload_one_byte_over_the_cap_is_refused_identically_by_ref_and_seal_paths() -> Result<()> {
    let oversize = vec![0u8; MAX_TEAM_DOCUMENT_BYTES + 1];
    let path = scratch_repo_path(FIXTURE);
    Repository::init(&path).map_err(|error| Error::Validation { reason: error.to_string() })?;
    let repo_path = path.to_string_lossy().into_owned();
    let key = DeviceKey::load_or_create_marked(&MemoryVault::default())?.0;

    let by_ref = rejection_of(publish_team_document(&repo_path, DOCUMENT, PEER, &oversize));
    let by_seal = rejection_of(SignedUpdate::seal(&key, DOCUMENT, &oversize));

    assert_eq!(by_ref, Some(TeamDocumentRejection::TooLarge));
    assert_eq!(by_seal, by_ref);
    Ok(())
}

#[test]
fn a_payload_at_the_cap_is_accepted_by_both_paths() -> Result<()> {
    let at_cap = vec![0u8; MAX_TEAM_DOCUMENT_BYTES];
    let path = scratch_repo_path(FIXTURE);
    Repository::init(&path).map_err(|error| Error::Validation { reason: error.to_string() })?;
    let repo_path = path.to_string_lossy().into_owned();
    let key = DeviceKey::load_or_create_marked(&MemoryVault::default())?.0;

    publish_team_document(&repo_path, DOCUMENT, PEER, &at_cap)?;
    SignedUpdate::seal(&key, DOCUMENT, &at_cap)?;
    Ok(())
}
