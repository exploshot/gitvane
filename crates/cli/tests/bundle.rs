use crate::common;

use common::{REFUSED_EXIT, assert_failure, assert_success, json_in};
use std::path::Path;

const BUNDLE_FILE: &str = "transfer.bundle";
const GARBAGE_FILE: &str = "garbage.bundle";

fn branch_ref(fixture: &common::Fixture) -> String {
    fixture.repo.head().unwrap().name().unwrap().to_owned()
}

fn branch_name(fixture: &common::Fixture) -> String {
    branch_ref(fixture).trim_start_matches("refs/heads/").to_owned()
}

fn create_bundle(fixture: &common::Fixture, directory: &Path) -> String {
    let file = directory.join(BUNDLE_FILE).to_str().unwrap().to_owned();
    let (exit, reply) =
        json_in(&fixture.path, ["bundle", "create", file.as_str(), branch_name(fixture).as_str()]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "bundle.create", "bundleCreate");
    file
}

#[test]
fn bundle_create_writes_a_bundle_holding_the_branch() {
    let fixture = common::repository();
    let file = create_bundle(&fixture, fixture.temp.path());
    assert!(Path::new(&file).is_file());
    let (exit, reply) = json_in(&fixture.path, ["bundle", "verify", file.as_str()]);
    assert_eq!(exit, 0);
    let heads = reply["result"]["data"]["heads"].as_array().unwrap();
    assert_eq!(heads.len(), 1);
    assert_eq!(heads[0]["refName"], branch_ref(&fixture));
    assert_eq!(heads[0]["oid"], fixture.head.to_string());
    let (exit, reply) = json_in(&fixture.path, ["bundle", "create", file.as_str(), "--all"]);
    assert_eq!(exit, REFUSED_EXIT);
    assert_failure(&reply, "bundle_refused", "refused");
}

#[test]
fn bundle_verify_accepts_a_complete_bundle_and_refuses_a_foreign_file() {
    let fixture = common::repository();
    let file = create_bundle(&fixture, fixture.temp.path());
    let (exit, reply) = json_in(&fixture.path, ["bundle", "verify", file.as_str()]);
    assert_eq!(exit, 0);
    assert_success(&reply, "bundle.verify", "bundle.verify");
    assert_eq!(reply["result"]["data"]["heads"].as_array().unwrap().len(), 1);
    let garbage = fixture.temp.path().join(GARBAGE_FILE);
    std::fs::write(&garbage, "not a bundle\n").unwrap();
    let (exit, reply) = json_in(&fixture.path, ["bundle", "verify", garbage.to_str().unwrap()]);
    assert_eq!(exit, REFUSED_EXIT);
    assert_failure(&reply, "bundle_refused", "refused");
}

#[test]
fn bundle_fetch_imports_refs_into_another_repository() {
    let source = common::repository();
    let file = create_bundle(&source, source.temp.path());
    let empty = tempfile::tempdir().unwrap();
    let repository = empty.path().canonicalize().unwrap().join("repository");
    let imported = git2::Repository::init(&repository).unwrap();
    assert!(imported.find_reference(&remote_ref).is_err());
    let (exit, reply) = json_in(&repository, ["bundle", "fetch", file.as_str()]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "bundle.fetch", "bundleFetch");
    assert_eq!(reply["result"]["data"]["heads"].as_array().unwrap().len(), 1);
    assert_eq!(imported.refname_to_id(&remote_ref).unwrap(), source.head);
}
