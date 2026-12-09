use crate::common;

use common::{commit_all, scratch_repo_path, write_file};
use git_engine::{GitEnvironmentPolicy, bundle_create, bundle_fetch, bundle_verify};
use git2::Repository;
use shared_errors::Error;
use shared_types::{BundleCreateRequest, BundleFetchRequest};
use std::fs;

const FILE: &str = "bundled.txt";
const CONTENT: &str = "bundled\n";
const BUNDLE_FILE: &str = "transfer.bundle";
const LOCAL: GitEnvironmentPolicy = GitEnvironmentPolicy::HonourCaller;
const REFUSED_DESTINATIONS: [&str; 7] = [
    "refs/heads/*:refs/*",
    "refs/heads/*:refs/h*",
    "refs/heads/*:refs/t*",
    "refs/heads/*:refs/tags/*",
    "refs/heads/*:refs/heads/*",
    "refs/heads/*:refs/remotes/origin/*",
    "refs/heads/*:refs/remotes/bundle/../../heads/*",
];
const ALLOWED_DESTINATION: &str = "refs/heads/*:refs/remotes/bundle/*";

struct Pair {
    source: String,
    target: String,
    file: String,
}

fn pair(name: &str) -> Pair {
    let source = scratch_repo_path(name);
    let repo = Repository::init(&source).unwrap();
    write_file(&source, FILE, CONTENT);
    commit_all(&repo, "bundled", None);
    let target = scratch_repo_path(name);
    Repository::init(&target).unwrap();
    let file = source.join(BUNDLE_FILE).to_str().unwrap().to_owned();
    let source = source.to_str().unwrap().to_owned();
    let request = BundleCreateRequest { file: file.clone(), revisions: Vec::new(), all: true };
    bundle_create(&source, &request, LOCAL).unwrap();
    Pair { source, target: target.to_str().unwrap().to_owned(), file }
}

fn fetch(pair: &Pair, refspec: &str) -> Result<(), Error> {
    let request =
        BundleFetchRequest { file: pair.file.clone(), refspecs: vec![refspec.to_owned()] };
    bundle_fetch(&pair.target, &request, LOCAL).map(drop)
}

#[test]
fn fetch_refuses_every_destination_outside_the_bundle_namespace() {
    let pair = pair("bundle-destinations");
    assert!(REFUSED_DESTINATIONS.len() > 1);
    for refspec in REFUSED_DESTINATIONS {
        let error = fetch(&pair, refspec).unwrap_err();
        assert!(matches!(error, Error::BundleDestinationRefused { .. }), "{refspec}: {error}");
    }
    let target = Repository::open(&pair.target).unwrap();
    assert_eq!(target.references().unwrap().count(), 0);
    fetch(&pair, ALLOWED_DESTINATION).unwrap();
    assert_eq!(target.references().unwrap().count(), 1);
}

#[test]
fn fetch_refuses_option_like_and_forced_refspecs_before_running_git() {
    let pair = pair("bundle-options");
    for refspec in ["--upload-pack=x", "+refs/heads/*:refs/remotes/bundle/*"] {
        let error = fetch(&pair, refspec).unwrap_err();
        assert!(matches!(error, Error::Validation { .. }), "{refspec}: {error}");
    }
}

#[test]
fn host_runtimes_refuse_every_bundle_operation() {
    let pair = pair("bundle-host");
    let host = GitEnvironmentPolicy::ScrubInherited;
    let other = format!("{}.other", pair.file);
    let create = BundleCreateRequest { file: other.clone(), revisions: Vec::new(), all: true };
    let fetch = BundleFetchRequest { file: pair.file.clone(), refspecs: Vec::new() };
    let refused = [
        bundle_create(&pair.source, &create, host).map(drop),
        bundle_fetch(&pair.target, &fetch, host).map(drop),
        bundle_verify(&pair.source, &pair.file, host).map(drop),
    ];
    assert_eq!(refused.len(), 3);
    for result in refused {
        assert!(matches!(result.unwrap_err(), Error::BundleRefused { .. }));
    }
    assert!(fs::metadata(&other).is_err());
}
