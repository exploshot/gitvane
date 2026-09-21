use dependency_insights::revision;
use shared_types::{DependencyInsightStatus, Ecosystem, PackageSource, ResolutionState};
use std::collections::BTreeMap;

#[test]
fn revision_resolves_nested_cargo_workspace_and_missing_lock_explicitly() {
    let documents = BTreeMap::from([
        (
            "Cargo.toml".to_owned(),
            b"[workspace]\nmembers=['member']\n[workspace.dependencies]\nserde='1'\n".to_vec(),
        ),
        (
            "member/Cargo.toml".to_owned(),
            b"[package]\nname='member'\nversion='1.0.0'\n[dependencies]\nserde.workspace=true\n"
                .to_vec(),
        ),
    ]);
    let rows = revision::analyze(&documents, &[Ecosystem::CratesIo]).expect("workspace parsed");
    assert!(!rows.is_empty());
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].identity.workspace_root, "");
    assert_eq!(rows[0].resolution_state, ResolutionState::LockfileMissing);
    assert_ne!(rows[0].status, DependencyInsightStatus::Clear);
}

#[test]
fn revision_registry_configuration_prevents_public_cargo_classification() {
    let documents = BTreeMap::from([
        (
            "Cargo.toml".to_owned(),
            b"[package]\nname='app'\nversion='1.0.0'\n[dependencies]\nprivate_name='1'\n".to_vec(),
        ),
        (".cargo/config.toml".to_owned(), b"[source.crates-io]\nreplace-with='private'\n".to_vec()),
    ]);
    let rows = revision::analyze(&documents, &[Ecosystem::CratesIo]).expect("configured registry");
    assert!(!rows.is_empty());
    assert!(rows.iter().all(|row| row.identity.source != PackageSource::Registry
        && row.status == DependencyInsightStatus::Unsupported));
}

#[test]
fn revision_rejects_competing_npm_lockfiles() {
    let documents = BTreeMap::from([
        ("package.json".to_owned(), b"{}".to_vec()),
        ("package-lock.json".to_owned(), b"{}".to_vec()),
        ("pnpm-lock.yaml".to_owned(), b"{}".to_vec()),
    ]);
    assert!(revision::analyze(&documents, &[Ecosystem::Npm]).is_err());
}
