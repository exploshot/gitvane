use std::collections::BTreeMap;

use shared_types::Ecosystem;

use super::test_counts;

#[test]
fn cargo_revision_parses_each_workspace_document_once() {
    const MEMBER_COUNT: usize = 3;
    const MANIFEST_COUNT: usize = MEMBER_COUNT + 1;
    const LOCKFILE_COUNT: usize = 1;
    let mut documents = BTreeMap::from([
        (
            "Cargo.toml".to_owned(),
            b"[workspace]\nmembers=['alpha','beta','gamma']\n[workspace.dependencies]\nserde='1'\n"
                .to_vec(),
        ),
        (
            "Cargo.lock".to_owned(),
            b"version = 3\n[[package]]\nname = 'serde'\nversion = '1.0.0'\nsource = 'registry+https://github.com/rust-lang/crates.io-index'\n"
                .to_vec(),
        ),
    ]);
    for member in ["alpha", "beta", "gamma"] {
        documents.insert(
            format!("{member}/Cargo.toml"),
            format!("[package]\nname='{member}'\nversion='1.0.0'\n[dependencies]\nserde.workspace=true\n")
                .into_bytes(),
        );
    }
    assert_eq!(documents.len(), MANIFEST_COUNT + LOCKFILE_COUNT);
    test_counts::reset();
    let rows = crate::revision::analyze(&documents, &[Ecosystem::CratesIo])
        .expect("workspace revision should analyze");
    assert_eq!(rows.len(), MANIFEST_COUNT);
    assert_eq!(test_counts::counts(), (MANIFEST_COUNT, LOCKFILE_COUNT));
}
