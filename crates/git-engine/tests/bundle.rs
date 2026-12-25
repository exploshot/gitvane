use crate::common;

use common::{commit_all, scratch_repo_path, write_file};
use git_engine::{GitEnvironmentPolicy, bundle_create, bundle_fetch, bundle_verify};
use git2::Repository;
use shared_errors::Error;
use shared_types::{BundleCreateRequest, BundleFetchRequest};
use std::collections::HashSet;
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
const ENV: GitEnvironmentPolicy = GitEnvironmentPolicy::ScrubInherited;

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
    bundle_fetch(&pair.target, &request, ENV).map(drop)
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
        ENV,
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
        ENV,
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
        ENV,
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

fn distinct(
    (prerequisites, heads): (Vec<String>, Vec<(String, String)>),
) -> (Vec<String>, Vec<(String, String)>) {
    let mut names = HashSet::new();
    let heads = heads.into_iter().filter(|(_, name)| names.insert(name.clone())).collect();
    (prerequisites, heads)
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
    let blob = repo.blob(b"tagged\n").unwrap();
    repo.tag("blob", &repo.find_object(blob, None).unwrap(), &test_signature(), "blob", false)
        .unwrap();
    repo.reference("refs/remotes/origin/main", base, true, "seed").unwrap();
    repo.reference_symbolic("refs/remotes/origin/HEAD", "refs/remotes/origin/main", true, "seed")
        .unwrap();
    let ahead =
        commit_staged_to(&repo, Some("refs/heads/ahead"), &[base], "ahead", &test_signature());
    commit_staged_to(
        &repo,
        Some("refs/heads/merged"),
        &[base, ahead],
        "merge both sides",
        &test_signature(),
    );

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
            revisions: vec!["ahead".to_owned(), "^feature".to_owned()],
            all: false,
            git_args: vec!["ahead".to_owned(), "^feature".to_owned()],
        },
        ArgumentFormCase {
            label: "caret_bang_parents",
            revisions: vec!["ahead^!".to_owned()],
            all: false,
            git_args: vec!["ahead^!".to_owned()],
        },
        ArgumentFormCase {
            label: "caret_at_merge_parents",
            revisions: vec!["merged^@".to_owned()],
            all: false,
            git_args: vec!["merged^@".to_owned()],
        },
        ArgumentFormCase {
            label: "all_without_an_annotated_tag",
            revisions: vec!["^v1".to_owned()],
            all: true,
            git_args: vec!["--all".to_owned(), "^v1".to_owned()],
        },
        ArgumentFormCase {
            label: "all_without_the_commit_of_a_tag",
            revisions: vec!["^v1^{}".to_owned()],
            all: true,
            git_args: vec!["--all".to_owned(), "^v1^{}".to_owned()],
        },
        ArgumentFormCase {
            label: "tag_of_an_excluded_commit",
            revisions: vec!["v1".to_owned(), "^feature".to_owned()],
            all: false,
            git_args: vec!["v1".to_owned(), "^feature".to_owned()],
        },
        ArgumentFormCase {
            label: "tagged_blob",
            revisions: vec!["blob".to_owned(), "ahead".to_owned(), "HEAD".to_owned()],
            all: false,
            git_args: vec!["blob".to_owned(), "ahead".to_owned(), "HEAD".to_owned()],
        },
    ];
    assert_eq!(cases.len(), 16, "argument-form table must cover every case under review");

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
        assert_eq!(mine, distinct(real), "argument form {} diverges from real git", case.label);
    }

    let nothing_left = [main_short.as_str(), "^feature"];
    let real = std::process::Command::new("git")
        .args(["bundle", "create", "real-empty.bundle"])
        .args(nothing_left)
        .current_dir(&source)
        .output()
        .unwrap();
    assert!(!real.status.success(), "real git refuses an empty bundle");
    let request = BundleCreateRequest {
        file: source.join("mine-empty.bundle").to_str().unwrap().to_owned(),
        revisions: nothing_left.map(str::to_owned).to_vec(),
        all: false,
    };
    let error = bundle_create(source.to_str().unwrap(), &request).unwrap_err();
    assert!(matches!(error, Error::BundleRefused { .. }), "{error}");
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

#[test]
fn fetch_refuses_a_bundle_whose_pack_is_missing_the_commits_tree() {
    let source_path = scratch_repo_path("bundle-missing-tree-source");
    let source = Repository::init(&source_path).unwrap();
    write_file(&source_path, FILE, CONTENT);
    stage_all(&source);
    let commit = commit_all(&source, "only commit", None);

    let target_path = scratch_repo_path("bundle-missing-tree-target");
    Repository::init(&target_path).unwrap();

    let mut builder = source.packbuilder().unwrap();
    builder.insert_object(commit, None).unwrap();
    let mut buf = git2::Buf::new();
    builder.write_buf(&mut buf).unwrap();

    let mut header = Vec::new();
    header.extend_from_slice(b"# v2 git bundle\n");
    header.extend_from_slice(format!("{commit} refs/heads/hostile\n").as_bytes());
    header.push(b'\n');
    header.extend_from_slice(&buf);
    let bundle_path = source_path.join("hostile.bundle");
    std::fs::write(&bundle_path, &header).unwrap();

    let request = BundleFetchRequest {
        file: bundle_path.to_str().unwrap().to_owned(),
        refspecs: vec!["refs/heads/hostile:refs/remotes/bundle/hostile".to_owned()],
    };
    let error = bundle_fetch(target_path.to_str().unwrap(), &request, ENV).unwrap_err();
    assert!(matches!(error, Error::BundleRefused { .. }), "{error}");

    let target = Repository::open(&target_path).unwrap();
    assert_eq!(
        target.references().unwrap().count(),
        0,
        "no ref may move when the bundle's reachable objects are incomplete"
    );
}

#[test]
fn fetch_into_a_shallow_repository_succeeds() {
    let source_path = scratch_repo_path("bundle-shallow-source");
    let source = Repository::init(&source_path).unwrap();
    write_file(&source_path, FILE, CONTENT);
    stage_all(&source);
    let first = commit_all(&source, "first", None);
    write_file(&source_path, FILE, "second\n");
    stage_all(&source);
    let second = commit_all(&source, "second", Some(first));

    let target_path = scratch_repo_path("bundle-shallow-target");
    std::fs::remove_dir_all(&target_path).ok();
    run_real_git(
        source_path.parent().unwrap(),
        &[
            "clone",
            "--quiet",
            "--depth",
            "1",
            &format!("file://{}", source_path.display()),
            target_path.to_str().unwrap(),
        ],
    );
    assert!(target_path.join(".git/shallow").exists(), "the target clone must be shallow");

    write_file(&source_path, FILE, "third\n");
    stage_all(&source);
    let third = commit_all(&source, "third", Some(second));
    let bundle_path = source_path.join(BUNDLE_FILE);
    let request = BundleCreateRequest {
        file: bundle_path.to_str().unwrap().to_owned(),
        revisions: vec![format!("^{second}")],
        all: true,
    };
    bundle_create(source_path.to_str().unwrap(), &request).unwrap();

    let fetch_request =
        BundleFetchRequest { file: bundle_path.to_str().unwrap().to_owned(), refspecs: Vec::new() };
    bundle_fetch(target_path.to_str().unwrap(), &fetch_request, ENV).unwrap();
    let target = Repository::open(&target_path).unwrap();
    assert!(target.find_commit(third).is_ok(), "the shallow target must gain the new commit");
}

struct Incoming {
    source: Repository,
    target: Repository,
    target_path: PathBuf,
    file: String,
    base: git2::Oid,
    tip: git2::Oid,
}

fn incoming(name: &str) -> Incoming {
    let source_path = scratch_repo_path(name);
    let source = Repository::init(&source_path).unwrap();
    write_file(&source_path, FILE, CONTENT);
    stage_all(&source);
    let signature = test_signature();
    let base = commit_staged_to(&source, Some("refs/heads/work"), &[], "base", &signature);
    source
        .tag("v1", source.find_commit(base).unwrap().as_object(), &signature, "v1", false)
        .unwrap();
    write_file(&source_path, FILE, "next\n");
    stage_all(&source);
    let tip = commit_staged_to(&source, Some("refs/heads/work"), &[base], "tip", &signature);
    commit_staged_to(&source, Some("refs/heads/other"), &[base], "other", &signature);
    let file = source_path.join(BUNDLE_FILE).to_str().unwrap().to_owned();
    let request = BundleCreateRequest { file: file.clone(), revisions: Vec::new(), all: true };
    bundle_create(source_path.to_str().unwrap(), &request).unwrap();
    let target_path = scratch_repo_path(name);
    let target = Repository::init(&target_path).unwrap();
    Incoming { source, target, target_path, file, base, tip }
}

impl Incoming {
    fn fetch_into(&self, path: &Path, refspecs: &[&str]) -> Result<(), Error> {
        let refspecs = refspecs.iter().map(|refspec| (*refspec).to_owned()).collect();
        let request = BundleFetchRequest { file: self.file.clone(), refspecs };
        bundle_fetch(path.to_str().unwrap(), &request, ENV).map(drop)
    }

    fn fetch(&self, refspecs: &[&str]) -> Result<(), Error> {
        self.fetch_into(&self.target_path, refspecs)
    }

    fn object_files(&self) -> Vec<String> {
        let objects = self.target.commondir().join("objects");
        let mut names: Vec<String> = [objects.clone(), objects.join("pack")]
            .iter()
            .flat_map(|directory| std::fs::read_dir(directory).unwrap())
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn refs(&self) -> Vec<(String, git2::Oid)> {
        self.target
            .references()
            .unwrap()
            .map(|reference| {
                let reference = reference.unwrap();
                (reference.name().unwrap().to_owned(), reference.target().unwrap())
            })
            .collect()
    }
}

#[test]
fn fetch_from_a_linked_worktree_stores_the_pack_in_the_common_directory() {
    let incoming = incoming("bundle-linked-worktree");
    let signature = test_signature();
    commit_staged_to(&incoming.target, Some("HEAD"), &[], "local", &signature);
    let linked = scratch_repo_path("bundle-linked-worktree-checkout");
    incoming.target.worktree("linked", &linked, None).unwrap();
    incoming.fetch_into(&linked, &["work:refs/remotes/bundle/work"]).unwrap();
    assert_eq!(incoming.target.refname_to_id("refs/remotes/bundle/work").unwrap(), incoming.tip);
    assert!(incoming.target.find_commit(incoming.tip).is_ok());
    let packs = incoming.object_files().iter().filter(|name| name.ends_with(".pack")).count();
    assert_eq!(packs, 1);
}

#[test]
fn fetch_refuses_a_head_whose_name_is_no_reference_name() {
    for name in ["refs/heads/a..b", "refs/heads/x~1", "refs/heads/end.lock", "refs/heads/"] {
        let incoming = incoming("bundle-bad-name");
        let bytes = std::fs::read(&incoming.file).unwrap();
        let mut hostile = format!("# v2 git bundle\n{} {name}\n\n", incoming.tip).into_bytes();
        hostile.extend_from_slice(&bytes[pack_offset(Path::new(&incoming.file))..]);
        std::fs::write(&incoming.file, hostile).unwrap();
        let before = incoming.object_files();
        let error = incoming.fetch(&[]).unwrap_err();
        assert!(matches!(error, Error::BundleRefused { .. }), "{name}: {error}");
        assert!(incoming.refs().is_empty(), "{name}");
        assert_eq!(incoming.object_files(), before, "{name}");
    }
}

#[test]
fn fetch_expands_short_sources_and_refuses_a_missing_one() {
    let incoming = incoming("bundle-short-sources");
    let before = incoming.object_files();
    for refspecs in [
        &["work:refs/remotes/bundle/work", "missing:refs/remotes/bundle/missing"][..],
        &["missing"],
        &["work:refs/remotes/bundle/one", "other:refs/remotes/bundle/one"],
        &["refs/heads/*:refs/remotes/bundle/one"],
        &["refs/heads/*"],
    ] {
        let error = incoming.fetch(refspecs).unwrap_err();
        assert!(matches!(error, Error::BundleRefused { .. }), "{refspecs:?}: {error}");
        assert!(incoming.refs().is_empty(), "{refspecs:?}");
        assert_eq!(incoming.object_files(), before, "{refspecs:?}");
    }
    let tag = incoming.source.refname_to_id("refs/tags/v1").unwrap();
    incoming
        .fetch(&["work:refs/remotes/bundle/work", "v1:refs/remotes/bundle/v1", "other"])
        .unwrap();
    assert_eq!(
        incoming.refs(),
        [
            ("refs/remotes/bundle/v1".to_owned(), tag),
            ("refs/remotes/bundle/work".to_owned(), incoming.tip)
        ]
    );
}

#[test]
fn fetch_leaves_out_the_sources_of_a_negative_refspec() {
    let incoming = incoming("bundle-negative");
    incoming.fetch(&["refs/heads/*:refs/remotes/bundle/*", "^refs/heads/o*"]).unwrap();
    assert_eq!(incoming.refs(), [("refs/remotes/bundle/work".to_owned(), incoming.tip)]);
}

#[test]
fn fetch_refuses_an_update_that_is_no_fast_forward_and_moves_nothing() {
    let incoming = incoming("bundle-not-fast-forward");
    let moved = "refs/remotes/bundle/moved";
    let tag = incoming.source.refname_to_id("refs/tags/v1").unwrap();
    incoming.fetch(&[&format!("v1:{moved}")]).unwrap();
    incoming.fetch(&[&format!("work:{moved}")]).unwrap();
    assert_eq!(incoming.refs(), [(moved.to_owned(), incoming.tip)]);
    let before = incoming.object_files();
    for source in ["other", "v1"] {
        let refspec = format!("{source}:{moved}");
        let error = incoming.fetch(&["other:refs/remotes/bundle/fresh", &refspec]).unwrap_err();
        assert!(matches!(error, Error::BundleRefused { .. }), "{source}: {error}");
        assert_eq!(incoming.refs(), [(moved.to_owned(), incoming.tip)], "{source}");
        assert_eq!(incoming.object_files(), before, "{source}");
    }
    assert_eq!(incoming.target.find_tag(tag).unwrap().target_id(), incoming.base);
}

#[test]
fn verify_accepts_a_prerequisite_exactly_when_its_history_is_complete() {
    let incoming = incoming("bundle-prerequisite");
    let source_path = incoming.source.workdir().unwrap();
    let file = source_path.join("incremental.bundle").to_str().unwrap().to_owned();
    let request = BundleCreateRequest {
        file: file.clone(),
        revisions: vec!["work".to_owned(), "^v1".to_owned()],
        all: false,
    };
    bundle_create(source_path.to_str().unwrap(), &request).unwrap();
    let (prerequisites, _) = read_bundle_header(Path::new(&file));
    assert_eq!(prerequisites, [incoming.base.to_string()]);
    let target = incoming.target_path.to_str().unwrap();
    let source_odb = incoming.source.odb().unwrap();
    let target_odb = incoming.target.odb().unwrap();
    let base = incoming.source.find_commit(incoming.base).unwrap();
    let tree = base.tree().unwrap();
    let blob = tree.get_name(FILE).unwrap().id();
    for oid in [incoming.base, tree.id(), blob] {
        let error = bundle_verify(target, &file).unwrap_err();
        assert!(matches!(error, Error::BundleRefused { .. }), "{error}");
        let object = source_odb.read(oid).unwrap();
        target_odb.write(object.kind(), object.data()).unwrap();
    }
    bundle_verify(target, &file).unwrap();
}

#[cfg(unix)]
#[test]
fn stored_files_have_the_modes_git_gives_them() {
    use std::os::unix::fs::PermissionsExt;
    let incoming = incoming("bundle-modes");
    incoming.target.config().unwrap().set_str("core.sharedRepository", "0640").unwrap();
    incoming.fetch(&[]).unwrap();
    let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
    let pack = incoming.target.commondir().join("objects/pack");
    let modes: Vec<u32> =
        std::fs::read_dir(pack).unwrap().map(|entry| mode(&entry.unwrap().path())).collect();
    assert_eq!(modes, [0o440, 0o440]);
    let plain = incoming.target_path.join("plain");
    std::fs::write(&plain, "").unwrap();
    assert_eq!(mode(Path::new(&incoming.file)), mode(&plain));
}
