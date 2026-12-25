use crate::common;

use common::{commit_all, scratch_repo_path, write_file};
use git_engine::{bundle_create, bundle_fetch, bundle_verify};
use git2::Repository;
use shared_errors::Error;
use shared_types::{BundleCreateRequest, BundleFetchRequest};
use std::path::{Path, PathBuf};
use test_support::{commit_staged_to, stage_all, test_signature};

const FILE: &str = "bundled.txt";
const CONTENT: &str = "bundled\n";
const BUNDLE_FILE: &str = "transfer.bundle";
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
const PACK_MAGIC: &[u8; 4] = b"PACK";

struct Pair {
    target: String,
    file: String,
}

fn pair(name: &str) -> Pair {
    let source = scratch_repo_path(name);
    let repo = Repository::init(&source).unwrap();
    write_file(&source, FILE, CONTENT);
    stage_all(&repo);
    commit_all(&repo, "bundled", None);
    let target = scratch_repo_path(name);
    Repository::init(&target).unwrap();
    let file = source.join(BUNDLE_FILE).to_str().unwrap().to_owned();
    let source = source.to_str().unwrap().to_owned();
    let request = BundleCreateRequest { file: file.clone(), revisions: Vec::new(), all: true };
    bundle_create(&source, &request).unwrap();
    Pair { target: target.to_str().unwrap().to_owned(), file }
}

fn fetch(pair: &Pair, refspec: &str) -> Result<(), Error> {
    let request =
        BundleFetchRequest { file: pair.file.clone(), refspecs: vec![refspec.to_owned()] };
    bundle_fetch(&pair.target, &request).map(drop)
}

fn read_bundle_header(path: &Path) -> (Vec<String>, Vec<(String, String)>) {
    let bytes = std::fs::read(path).unwrap();
    let blank = bytes.windows(2).position(|window| window == b"\n\n").unwrap();
    let header = std::str::from_utf8(&bytes[..blank + 1]).unwrap();
    let mut prerequisites = Vec::new();
    let mut heads = Vec::new();
    for line in header.lines().skip(1) {
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix('-') {
            prerequisites.push(rest.split(' ').next().unwrap().to_owned());
        } else {
            let mut parts = line.splitn(2, ' ');
            let oid = parts.next().unwrap().to_owned();
            let name = parts.next().unwrap().to_owned();
            heads.push((oid, name));
        }
    }
    (prerequisites, heads)
}

fn pack_offset(path: &Path) -> usize {
    let bytes = std::fs::read(path).unwrap();
    bytes.windows(4).position(|window| window == PACK_MAGIC).unwrap()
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
fn create_refuses_an_unknown_dash_prefixed_revision() {
    let source = scratch_repo_path("bundle-unknown-flag");
    let repo = Repository::init(&source).unwrap();
    write_file(&source, FILE, CONTENT);
    stage_all(&repo);
    commit_all(&repo, "initial", None);
    let file = source.join(BUNDLE_FILE).to_str().unwrap().to_owned();
    let request =
        BundleCreateRequest { file, revisions: vec!["--since=yesterday".to_owned()], all: false };
    let error = bundle_create(source.to_str().unwrap(), &request).unwrap_err();
    assert!(matches!(error, Error::Validation { .. }), "{error}");
}

#[test]
fn create_refuses_an_empty_bundle() {
    let source = scratch_repo_path("bundle-empty");
    let repo = Repository::init(&source).unwrap();
    write_file(&source, FILE, CONTENT);
    stage_all(&repo);
    commit_all(&repo, "initial", None);
    let file = source.join(BUNDLE_FILE).to_str().unwrap().to_owned();
    let request =
        BundleCreateRequest { file, revisions: vec!["main..main".to_owned()], all: false };
    let error = bundle_create(source.to_str().unwrap(), &request).unwrap_err();
    assert!(matches!(error, Error::BundleRefused { .. }), "{error}");
}

#[test]
fn create_selects_refs_named_by_branches_flag_only() {
    let source = scratch_repo_path("bundle-branches-flag");
    let repo = Repository::init(&source).unwrap();
    write_file(&source, FILE, CONTENT);
    stage_all(&repo);
    let base = commit_all(&repo, "initial", None);
    repo.branch("feature", &repo.find_commit(base).unwrap(), false).unwrap();
    repo.tag_lightweight("v1", repo.find_commit(base).unwrap().as_object(), false).unwrap();
    let file = source.join(BUNDLE_FILE).to_str().unwrap().to_owned();
    let request = BundleCreateRequest {
        file: file.clone(),
        revisions: vec!["--branches".to_owned()],
        all: false,
    };
    bundle_create(source.to_str().unwrap(), &request).unwrap();
    let (_, heads) = read_bundle_header(Path::new(&file));
    let names: Vec<&str> = heads.iter().map(|(_, name)| name.as_str()).collect();
    assert!(names.contains(&"refs/heads/main") || names.contains(&"refs/heads/master"));
    assert!(names.contains(&"refs/heads/feature"));
    assert!(!names.iter().any(|name| name.starts_with("refs/tags/")));
}

#[test]
fn create_symmetric_difference_excludes_the_merge_base_as_a_prerequisite() {
    let source = scratch_repo_path("bundle-symmetric-difference");
    let repo = Repository::init(&source).unwrap();
    write_file(&source, FILE, CONTENT);
    stage_all(&repo);
    let base = commit_all(&repo, "base", None);
    let base_commit = repo.find_commit(base).unwrap();
    let head_ref = repo.head().unwrap();
    let main_name = head_ref.name().unwrap().to_owned();
    repo.branch("feature-side", &base_commit, false).unwrap();
    write_file(&source, FILE, "main-side\n");
    stage_all(&repo);
    let main_tip = commit_all(&repo, "main side", Some(base));
    repo.set_head("refs/heads/feature-side").unwrap();
    repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force())).unwrap();
    write_file(&source, "feature.txt", "feature-side\n");
    stage_all(&repo);
    let feature_tip_oid = {
        let mut index = repo.index().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let signature = git2::Signature::now("Test Author", "author@example.test").unwrap();
        repo.commit(
            Some("refs/heads/feature-side"),
            &signature,
            &signature,
            "feature side",
            &tree,
            &[&base_commit],
        )
        .unwrap()
    };
    repo.set_head(&main_name).unwrap();
    repo.checkout_head(Some(git2::build::CheckoutBuilder::new().force())).unwrap();
    let file = source.join(BUNDLE_FILE).to_str().unwrap().to_owned();
    let branch_short = main_name.strip_prefix("refs/heads/").unwrap();
    let request = BundleCreateRequest {
        file: file.clone(),
        revisions: vec![format!("{branch_short}...feature-side")],
        all: false,
    };
    bundle_create(source.to_str().unwrap(), &request).unwrap();
    let (prerequisites, heads) = read_bundle_header(Path::new(&file));
    assert_eq!(prerequisites, vec![base.to_string()]);
    let mut oids: Vec<String> = heads.iter().map(|(oid, _)| oid.clone()).collect();
    oids.sort();
    let mut expected = vec![main_tip.to_string(), feature_tip_oid.to_string()];
    expected.sort();
    assert_eq!(oids, expected);
}

#[test]
fn verify_refuses_a_truncated_bundle() {
    let pair = pair("bundle-truncated");
    let bytes = std::fs::read(&pair.file).unwrap();
    let offset = pack_offset(Path::new(&pair.file));
    std::fs::write(&pair.file, &bytes[..offset + 20]).unwrap();
    let error = bundle_fetch(
        &pair.target,
        &BundleFetchRequest { file: pair.file.clone(), refspecs: Vec::new() },
    )
    .unwrap_err();
    assert!(matches!(error, Error::BundleRefused { .. }), "{error}");
}

#[test]
fn verify_refuses_a_bundle_with_an_overflowing_pack_object_count() {
    let pair = pair("bundle-overflow-count");
    let mut bytes = std::fs::read(&pair.file).unwrap();
    let offset = pack_offset(Path::new(&pair.file));
    bytes[offset + 8..offset + 12].copy_from_slice(&0xFFFF_FFFFu32.to_be_bytes());
    std::fs::write(&pair.file, &bytes).unwrap();
    let error = bundle_fetch(
        &pair.target,
        &BundleFetchRequest { file: pair.file.clone(), refspecs: Vec::new() },
    )
    .unwrap_err();
    assert!(matches!(error, Error::BundleRefused { .. }), "{error}");
}

#[test]
fn verify_refuses_a_bundle_with_a_corrupted_trailing_checksum() {
    let pair = pair("bundle-bad-checksum");
    let mut bytes = std::fs::read(&pair.file).unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xFF;
    std::fs::write(&pair.file, &bytes).unwrap();
    let error = bundle_fetch(
        &pair.target,
        &BundleFetchRequest { file: pair.file.clone(), refspecs: Vec::new() },
    )
    .unwrap_err();
    assert!(matches!(error, Error::BundleRefused { .. }), "{error}");
}

fn run_real_git(dir: &Path, args: &[&str]) -> std::process::Output {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git binary available for comparison");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

fn real_git_bundle_header(
    dir: &Path,
    bundle_name: &str,
    args: &[&str],
) -> (Vec<String>, Vec<(String, String)>) {
    let path = dir.join(bundle_name);
    let mut full_args = vec!["bundle", "create", bundle_name];
    full_args.extend(args);
    run_real_git(dir, &full_args);
    read_bundle_header(&path)
}

fn mine_bundle_header(
    repo_path: &str,
    dir: &Path,
    bundle_name: &str,
    revisions: Vec<String>,
    all: bool,
) -> (Vec<String>, Vec<(String, String)>) {
    let path = dir.join(bundle_name);
    let request = BundleCreateRequest { file: path.to_str().unwrap().to_owned(), revisions, all };
    bundle_create(repo_path, &request).unwrap();
    read_bundle_header(&path)
}

struct ArgumentFormCase {
    label: &'static str,
    revisions: Vec<String>,
    all: bool,
    git_args: Vec<String>,
}

#[test]
fn create_matches_real_git_header_for_every_argument_form() {
    let source = scratch_repo_path("bundle-real-git-table");
    let repo = Repository::init(&source).unwrap();
    write_file(&source, FILE, CONTENT);
    stage_all(&repo);
    let base = commit_all(&repo, "base", None);
    let base_commit = repo.find_commit(base).unwrap();
    let main_ref = repo.head().unwrap().name().unwrap().to_owned();
    let main_short = main_ref.strip_prefix("refs/heads/").unwrap().to_owned();
    repo.branch("feature", &base_commit, false).unwrap();
    repo.branch("feat/sub", &base_commit, false).unwrap();
    repo.tag_lightweight("v1-light", base_commit.as_object(), false).unwrap();
    repo.tag("v1", base_commit.as_object(), &test_signature(), "annotated", false).unwrap();
    repo.reference("refs/remotes/origin/main", base, true, "seed").unwrap();
    repo.reference_symbolic("refs/remotes/origin/HEAD", "refs/remotes/origin/main", true, "seed")
        .unwrap();
    commit_staged_to(&repo, Some("refs/heads/ahead"), &[base], "ahead", &test_signature());

    let cases = vec![
        ArgumentFormCase {
            label: "all",
            revisions: Vec::new(),
            all: true,
            git_args: vec!["--all".to_owned()],
        },
        ArgumentFormCase {
            label: "branches",
            revisions: vec!["--branches".to_owned()],
            all: false,
            git_args: vec!["--branches".to_owned()],
        },
        ArgumentFormCase {
            label: "branches_prefix",
            revisions: vec!["--branches=feat".to_owned()],
            all: false,
            git_args: vec!["--branches=feat".to_owned()],
        },
        ArgumentFormCase {
            label: "branches_glob",
            revisions: vec!["--branches=feat*".to_owned()],
            all: false,
            git_args: vec!["--branches=feat*".to_owned()],
        },
        ArgumentFormCase {
            label: "tags",
            revisions: vec!["--tags".to_owned()],
            all: false,
            git_args: vec!["--tags".to_owned()],
        },
        ArgumentFormCase {
            label: "remotes",
            revisions: vec!["--remotes".to_owned()],
            all: false,
            git_args: vec!["--remotes".to_owned()],
        },
        ArgumentFormCase {
            label: "double_dot_range",
            revisions: vec![format!("{main_short}..ahead")],
            all: false,
            git_args: vec![format!("{main_short}..ahead")],
        },
        ArgumentFormCase {
            label: "triple_dot_range",
            revisions: vec![format!("{main_short}...ahead")],
            all: false,
            git_args: vec![format!("{main_short}...ahead")],
        },
        ArgumentFormCase {
            label: "empty_left_side_is_head",
            revisions: vec!["..ahead".to_owned()],
            all: false,
            git_args: vec!["..ahead".to_owned()],
        },
        ArgumentFormCase {
            label: "caret_exclusion",
            revisions: vec![main_short.clone(), "^feature".to_owned()],
            all: false,
            git_args: vec![main_short.clone(), "^feature".to_owned()],
        },
        ArgumentFormCase {
            label: "caret_bang_parents",
            revisions: vec!["ahead^!".to_owned()],
            all: false,
            git_args: vec!["ahead^!".to_owned()],
        },
    ];
    assert_eq!(cases.len(), 11, "argument-form table must cover every case under review");

    for case in cases {
        let mine = mine_bundle_header(
            source.to_str().unwrap(),
            &source,
            &format!("mine-{}.bundle", case.label),
            case.revisions,
            case.all,
        );
        let real = real_git_bundle_header(
            &source,
            &format!("real-{}.bundle", case.label),
            &case.git_args.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        assert_eq!(mine, real, "argument form {} diverges from real git", case.label);
    }
}

#[test]
fn create_all_matches_real_git_for_a_detached_head() {
    let source = scratch_repo_path("bundle-real-git-detached");
    let repo = Repository::init(&source).unwrap();
    write_file(&source, FILE, CONTENT);
    stage_all(&repo);
    let base = commit_all(&repo, "base", None);
    repo.set_head_detached(base).unwrap();
    let mine = mine_bundle_header(
        source.to_str().unwrap(),
        &source,
        "mine-detached.bundle",
        Vec::new(),
        true,
    );
    let real = real_git_bundle_header(&source, "real-detached.bundle", &["--all"]);
    assert_eq!(mine, real);
}

#[test]
fn create_all_matches_real_git_for_an_unborn_head_beside_other_refs() {
    let source = scratch_repo_path("bundle-real-git-unborn");
    let repo = Repository::init(&source).unwrap();
    write_file(&source, FILE, CONTENT);
    stage_all(&repo);
    commit_staged_to(&repo, Some("refs/heads/other"), &[], "other", &test_signature());
    repo.set_head("refs/heads/unborn-branch").unwrap();
    let mine = mine_bundle_header(
        source.to_str().unwrap(),
        &source,
        "mine-unborn.bundle",
        Vec::new(),
        true,
    );
    let real = real_git_bundle_header(&source, "real-unborn.bundle", &["--all"]);
    assert_eq!(mine, real);
}

#[test]
fn create_all_bundle_clones_and_passes_real_git_fsck() {
    let source = scratch_repo_path("bundle-real-git-fsck");
    let repo = Repository::init(&source).unwrap();
    write_file(&source, FILE, CONTENT);
    stage_all(&repo);
    commit_all(&repo, "base", None);
    let file = source.join(BUNDLE_FILE).to_str().unwrap().to_owned();
    let request = BundleCreateRequest { file: file.clone(), revisions: Vec::new(), all: true };
    bundle_create(source.to_str().unwrap(), &request).unwrap();

    let clone_dir: PathBuf = scratch_repo_path("bundle-real-git-fsck-clone");
    std::fs::remove_dir_all(&clone_dir).ok();
    run_real_git(&source, &["clone", "--quiet", file.as_str(), clone_dir.to_str().unwrap()]);
    run_real_git(&clone_dir, &["fsck", "--full"]);
}

#[test]
fn verify_reads_back_an_untouched_bundle() {
    let pair = pair("bundle-verify-untouched");
    let report = bundle_verify(&pair.target, &pair.file).unwrap();
    assert_eq!(report.heads.len(), 2, "{:?}", report.heads);
    let branch_heads =
        report.heads.iter().filter(|head| head.ref_name.starts_with("refs/heads/")).count();
    let head_lines = report.heads.iter().filter(|head| head.ref_name == "HEAD").count();
    assert_eq!(branch_heads, 1, "{:?}", report.heads);
    assert_eq!(head_lines, 1, "{:?}", report.heads);
}
