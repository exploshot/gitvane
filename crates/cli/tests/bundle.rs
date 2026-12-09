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
    let remote_ref = format!("refs/remotes/bundle/{}", branch_name(&source));
    assert!(imported.find_reference(&remote_ref).is_err());
    let (exit, reply) = json_in(&repository, ["bundle", "fetch", file.as_str()]);
    assert_eq!(exit, 0, "{reply}");
    assert_success(&reply, "bundle.fetch", "bundleFetch");
    assert_eq!(reply["result"]["data"]["heads"].as_array().unwrap().len(), 1);
    assert_eq!(imported.refname_to_id(&remote_ref).unwrap(), source.head);
}

#[test]
fn bundle_fetch_refuses_protected_forced_and_option_like_refspecs() {
    let source = common::repository();
    let file = create_bundle(&source, source.temp.path());
    let target = tempfile::tempdir().unwrap();
    let repository = target.path().canonicalize().unwrap().join("repository");
    let imported = git2::Repository::init(&repository).unwrap();
    let branch = branch_name(&source);
    let protected = format!("{branch}:refs/heads/{branch}");
    let wildcard = "refs/heads/*:refs/tags/*";
    let forced = format!("+{branch}:refs/remotes/bundle/{branch}");
    for refspec in [protected.as_str(), wildcard, forced.as_str(), "--upload-pack=x"] {
        let (exit, reply) = json_in(&repository, ["bundle", "fetch", file.as_str(), refspec]);
        assert_ne!(exit, 0, "{refspec}: {reply}");
    }
    assert_eq!(imported.references().unwrap().count(), 0);
}

#[test]
fn bundle_fetch_does_not_follow_tags_and_create_refuses_option_like_revisions() {
    let source = common::repository();
    let branch = branch_name(&source);
    let commit = source.repo.find_commit(source.head).unwrap();
    source.repo.tag_lightweight("v1", commit.as_object(), false).unwrap();
    let file = source.temp.path().join(BUNDLE_FILE).to_str().unwrap().to_owned();
    let (exit, reply) = json_in(&source.path, ["bundle", "create", file.as_str(), "--all"]);
    assert_eq!(exit, 0, "{reply}");
    let target = tempfile::tempdir().unwrap();
    let repository = target.path().canonicalize().unwrap().join("repository");
    let imported = git2::Repository::init(&repository).unwrap();
    let (exit, reply) = json_in(&repository, ["bundle", "fetch", file.as_str()]);
    assert_eq!(exit, 0, "{reply}");
    assert!(imported.find_reference("refs/tags/v1").is_err());
    assert!(imported.find_reference(&format!("refs/remotes/bundle/{branch}")).is_ok());
    let other = source.temp.path().join("other.bundle").to_str().unwrap().to_owned();
    let (exit, _) = json_in(&source.path, ["bundle", "create", other.as_str(), "--", "--all"]);
    assert_ne!(exit, 0);
}
