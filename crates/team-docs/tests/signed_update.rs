use std::cell::RefCell;
use std::collections::HashSet;

use shared_errors::{Error, Result, TeamDocumentRejection};
use team_docs::{
    DeviceKey, KeyVault, MultiplanDocument, ProgrammeOutline, ProgrammeStatement, SignedUpdate,
};

const DOCUMENT: &str = "multiplan-signed";
const SCOPE: &str = "repository";
const PEER: u64 = 1;
const TITLE: &str = "Rollout";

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

fn key() -> Result<DeviceKey> {
    Ok(DeviceKey::load_or_create_marked(&MemoryVault::default())?.0)
}

fn snapshot() -> Result<Vec<u8>> {
    let document = MultiplanDocument::new(PEER)?;
    let statement = ProgrammeStatement {
        outline: ProgrammeOutline { title: TITLE.to_owned(), goal: None, updated_at_ms: 1 },
        groups: Vec::new(),
        plans: Vec::new(),
        dependencies: Vec::new(),
        facts: Vec::new(),
    };
    document.state(&key()?.device_id(), Some(&statement))?;
    document.snapshot()
}

fn rejection<T>(result: Result<T>) -> Option<TeamDocumentRejection> {
    match result {
        Err(Error::TeamDocument { reason }) => Some(reason),
        _ => None,
    }
}

#[test]
fn unsigned_update_is_rejected() -> Result<()> {
    let trusted = HashSet::from([key()?.device_id()]);
    let reason = rejection(SignedUpdate::open(&snapshot()?, DOCUMENT, SCOPE, &trusted));
    assert_eq!(reason, Some(TeamDocumentRejection::UnsignedUpdate));
    Ok(())
}

#[test]
fn tampered_update_is_rejected() -> Result<()> {
    let signer = key()?;
    let trusted = HashSet::from([signer.device_id()]);
    let mut sealed = SignedUpdate::seal(&signer, DOCUMENT, &snapshot()?)?;
    let last = sealed.len() - 1;
    sealed[last] ^= 1;
    let reason = rejection(SignedUpdate::open(&sealed, DOCUMENT, SCOPE, &trusted));
    assert_eq!(reason, Some(TeamDocumentRejection::SignatureInvalid));
    Ok(())
}

#[test]
fn update_from_untrusted_device_is_rejected() -> Result<()> {
    let sealed = SignedUpdate::seal(&key()?, DOCUMENT, &snapshot()?)?;
    let trusted = HashSet::from([key()?.device_id()]);
    let reason = rejection(SignedUpdate::open(&sealed, DOCUMENT, SCOPE, &trusted));
    assert_eq!(reason, Some(TeamDocumentRejection::UntrustedDevice));
    Ok(())
}
