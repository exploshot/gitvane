use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use git2::{ConfigLevel, IndexEntry, IndexTime, Oid, Repository, WorktreeAddOptions};
use shared_errors::{Error, SubmoduleRemovalRefusal, SubmoduleUrlRefusal};
use shared_types::{
    SubmoduleCheckout, SubmoduleDirty, SubmoduleEntry, SubmoduleHead, SubmoduleIndexPin,
    SubmoduleInspection, SubmoduleIssue, SubmoduleIssueReason, SubmoduleListing, SubmoduleMetadata,
    SubmodulePin, SubmodulePresence, SubmoduleRefusal, SubmoduleUrl, SubmoduleUrlScheme,
};
use test_support::{isolate_ambient_git_config, signature, write_file};

const HEAD_REF: &str = "HEAD";
const AUTHOR_NAME: &str = "Test Author";
const AUTHOR_EMAIL: &str = "author@example.test";
const PARENT_DIRECTORY: &str = "parent";
const OUTSIDE_DIRECTORY: &str = "outside";
const LINKED_DIRECTORY: &str = "linked";
const LINKED_WORKTREE_NAME: &str = "linked";
const REAL_DIRECTORY: &str = "real";
const LINK_DIRECTORY: &str = "link";
const GITMODULES_FILE: &str = ".gitmodules";
const PLANTED_GITMODULES: &str = "planted-gitmodules";
const GIT_MARKER: &str = ".git";
const INDEX_FILE: &str = "index";
const CONFIG_FILE: &str = "config";
const README_FILE: &str = "README.md";
const README_BODY: &str = "parent\n";
const CHILD_FILE: &str = "child.txt";
const CHILD_BODY: &str = "child body\n";
const CHILD_BODY_LONGER: &str = "child body with more text\n";
const UNTRACKED_FILE: &str = "untracked.txt";
const UNTRACKED_BODY: &str = "scratch\n";
const PARENT_COMMIT: &str = "parent commit";
const CHILD_COMMIT: &str = "child commit";
const AUTOCRLF_KEY: &str = "core.autocrlf";
const EOL_KEY: &str = "core.eol";
const CORE_KEY_PREFIX: &str = "core.";
const AUTOCRLF_DISABLED: &str = "false";
const INVALID_FILTER_VALUE: &[u8] = b"\xff";
const WORKTREE_KEY: &str = "core.worktree";
const GITDIR_PREFIX: &str = "gitdir: ";
const MODULES_DIRECTORY: &str = ".git/modules";
const DELTA_GITDIR_PREFIX: &str = "../../";
const DELTA_WORKTREE_PREFIX: &str = "../../../";
const ORIGIN_PATH: &str = "origin-repo";
const DEFAULT_REMOTE_NAME: &str = "origin";
const ALTERNATE_ORIGIN_PATH: &str = "alternate-origin-repo";
const SOURCE_ALIAS_PATH: &str = "source-alias";
const UPDATED_PATH: &str = "updated";
const SOURCE_REWRITTEN_REASON: &str = "submodule source URL was rewritten";
const SUBMODULE_GITDIR_UNOWNED_REASON: &str =
    "submodule Git directory is not owned by this repository";
const SUBMODULE_FETCH_TIMEOUT_REASON: &str = "submodule fetch exceeded its time budget";
const FETCH_CALLBACK_CHECKPOINT_CALL: usize = 4;
const CLONE_CALLBACK_CHECKPOINT_CALL: usize = 3;
const FETCH_TIMEOUT_CALLBACK_DELAY: Duration = Duration::from_millis(10_050);
const INSTEAD_OF_SUFFIX: &str = ".insteadOf";

const GITLINK_MODE: u32 = 0o160_000;
const INDEX_STAGE_SHIFT: u16 = 12;
const STAGE_MERGED: u16 = 0;
const STAGE_BASE: u16 = 1;
const STAGE_OURS: u16 = 2;
const STAGE_THEIRS: u16 = 3;

const MAX_SUBMODULE_ENTRIES: usize = 256;
const OVERFLOW_GITLINK_COUNT: usize = 300;
const OVERFLOW_PATH_PREFIX: &str = "vendor/child-";
const OVERLONG_PATH_BYTES: usize = 1_100;
const OVERLONG_PATH_CHARACTER: &str = "a";
const MINIMUM_LISTED_ENTRIES: usize = 1;
const MINIMUM_REPORTED_ISSUES: usize = 1;
const MINIMUM_CHECKPOINT_CALLS: usize = 4;
const CANCEL_AFTER_CALLS: usize = 3;
const REJECTED_DECLARATION_COUNT: usize = 2;
const DECLARED_PAIR_COUNT: usize = 2;
const DECLARED_TRIPLE_COUNT: usize = 3;
const SINGLE_ENTRY_COUNT: usize = 1;
const NO_FINDINGS: u32 = 0;
const ONE_FINDING: u32 = 1;

const ALPHA_NAME: &str = "alpha";
const ALPHA_ALIAS_NAME: &str = "alpha-again";
const ALPHA_PATH: &str = "libs/alpha";
const ALPHA_PARENT: &str = "libs";
const BETA_NAME: &str = "beta";
const BETA_PATH: &str = "vendor/beta";
const GAMMA_NAME: &str = "gamma";
const GAMMA_PATH: &str = "libs/gamma";
const DELTA_NAME: &str = "delta";
const DELTA_PATH: &str = "libs/delta";
const NESTED_CHILD_NAME: &str = "nested/child";
const NESTED_OTHER_NAME: &str = "nested/other";
const NESTED_CHILD_PATH: &str = "libs/nested-child";
const NESTED_WORKTREE_PREFIX: &str = "../../../../";
const UNSAFE_NAME_PARENT_TRAVERSAL: &str = "../x";
const UNSAFE_NAME_EMBEDDED_TRAVERSAL: &str = "a/../b";
const UNSAFE_NAME_ABSOLUTE: &str = "/abs";
const UNSAFE_NAME_EMPTY_COMPONENT: &str = "a//b";
const UNSAFE_NAME_BACKSLASH_ESCAPED: &str = "a\\\\b";
const DEEP_NAME: &str = "deep";
const DEEP_PATH: &str = "libs/nested/deep";
const CONTAINED_PATH: &str = "contained";
const ESCAPING_NAME: &str = "escape";
const ESCAPING_PATH: &str = "../escape";
const DOTGIT_NAME: &str = "dotgit";
const DOTGIT_PATH: &str = ".git/hooks";
const OVERLONG_NAME: &str = "overlong";
const HOSTILE_PATH: &str = "libs/hostile";
const NAME_ESCAPING_PARENT: &str = "../escape";
const SENTINEL_FILE: &str = "sentinel.txt";
const SENTINEL_BODY: &str = "sentinel\n";

const HTTPS_URL: &str = "https://carol:s3cr3t@example.test/org/repo.git?token=abc#fragment";
const UNREACHABLE_HTTPS_URL: &str = "https://127.0.0.1:1/repository.git";
const HTTPS_DISPLAY: &str = "https://example.test/org/repo.git";
const SCP_URL: &str = "git@example.test:org/repo.git";
const SCP_DISPLAY: &str = "example.test:org/repo.git";
const RELATIVE_URL: &str = "../sibling.git";
const UNSUPPORTED_URL: &str = "telnet://example.test/repo.git";
const REJECTED_URL: &str = "--upload-pack=/tmp/x";
const SECRET_FRAGMENT: &str = "s3cr3t";
const USERINFO_MARKER: char = '@';
const QUERY_MARKER: char = '?';
const FRAGMENT_MARKER: char = '#';

const NON_UTF8_CONFIG_SECTION: &[u8] = b"[submodule \"\xff\"]\n\turl = https://example.test/x\n";

const ALPHA_DOTTED_NAME: &str = "alpha.child";
const ALPHA_DOTTED_PATH: &str = "libs/alpha-child";

const CRLF_QUOTED_NAME: &str = "qu\"ote";
const CRLF_QUOTED_PATH: &str = "crlf-quoted";
const CRLF_KEPT_NAME: &str = "kept";
const CRLF_KEPT_PATH: &str = "crlf-kept";
const CRLF_KEPT_URL: &str = "https://example.test/kept.git";
const RAW_CRLF_GITMODULES: &str = "[submodule \"qu\\\"ote\"]\r\n\tpath = crlf-quoted\r\n\turl = https://example.test/quoted.git\r\n[submodule \"kept\"]\r\n\tpath = crlf-kept\r\n\turl = https://example.test/kept.git";

const NO_CONFIG_SEARCH_PATH: &str = "";

struct Fixture {
    directory: tempfile::TempDir,
    parent: Repository,
}

impl Fixture {
    fn new() -> Self {
        isolate_ambient_git_config();
        let directory = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(directory.path().join(PARENT_DIRECTORY)).unwrap();
        std::fs::create_dir_all(directory.path().join(OUTSIDE_DIRECTORY)).unwrap();
        let parent = Repository::init(directory.path().join(PARENT_DIRECTORY)).unwrap();
        write_file(&directory.path().join(PARENT_DIRECTORY), README_FILE, README_BODY);
        let mut index = parent.index().unwrap();
        index.add_path(Path::new(README_FILE)).unwrap();
        index.write().unwrap();
        Self { directory, parent }
    }

    fn root(&self) -> &Path {
        self.directory.path()
    }

    fn parent_path(&self) -> PathBuf {
        self.root().join(PARENT_DIRECTORY)
    }

    fn outside_path(&self) -> PathBuf {
        self.root().join(OUTSIDE_DIRECTORY)
    }

    fn parent_argument(&self) -> String {
        self.parent_path().to_string_lossy().to_string()
    }

    fn commit_parent(&self) -> Oid {
        commit(&self.parent, PARENT_COMMIT)
    }

    fn stage_gitmodules(&self) {
        let mut index = self.parent.index().unwrap();
        index.add_path(Path::new(GITMODULES_FILE)).unwrap();
        index.write().unwrap();
    }

    fn stage_gitlink(&self, path: &str, oid: Oid) {
        let mut index = self.parent.index().unwrap();
        index.add(&gitlink_entry(path, oid, STAGE_MERGED)).unwrap();
        index.write().unwrap();
    }

    fn declare(&self, declarations: &[Declaration<'_>]) {
        write_gitmodules(&self.parent_path(), declarations);
    }

    fn list(&self) -> SubmoduleListing {
        git_engine::list_submodules(&self.parent_argument(), || Ok(())).unwrap()
    }

    fn inspect(&self, path: &str) -> SubmoduleInspection {
        git_engine::inspect_submodule(&self.parent_argument(), path, || Ok(())).unwrap()
    }
}

struct Declaration<'a> {
    name: &'a str,
    path: &'a str,
    url: &'a str,
}

fn declaration<'a>(name: &'a str, path: &'a str, url: &'a str) -> Declaration<'a> {
    Declaration { name, path, url }
}

fn write_gitmodules(root: &Path, declarations: &[Declaration<'_>]) {
    let mut text = String::new();
    for declaration in declarations {
        text.push_str(&format!("[submodule \"{}\"]\n", declaration.name));
        text.push_str(&format!("\tpath = {}\n", declaration.path));
        text.push_str(&format!("\turl = \"{}\"\n", declaration.url));
    }
    std::fs::write(root.join(GITMODULES_FILE), text).unwrap();
}

fn commit(repository: &Repository, message: &str) -> Oid {
    let mut index = repository.index().unwrap();
    let tree_oid = index.write_tree().unwrap();
    let tree = repository.find_tree(tree_oid).unwrap();
    let author = signature(AUTHOR_NAME, AUTHOR_EMAIL);
    let parents = match repository.head() {
        Ok(head) => vec![head.peel_to_commit().unwrap()],
        Err(_) => Vec::new(),
    };
    let borrowed: Vec<&git2::Commit<'_>> = parents.iter().collect();
    repository.commit(Some(HEAD_REF), &author, &author, message, &tree, &borrowed).unwrap()
}

fn gitlink_entry(path: &str, oid: Oid, stage: u16) -> IndexEntry {
    IndexEntry {
        ctime: IndexTime::new(0, 0),
        mtime: IndexTime::new(0, 0),
        dev: 0,
        ino: 0,
        mode: GITLINK_MODE,
        uid: 0,
        gid: 0,
        file_size: 0,
        id: oid,
        flags: stage << INDEX_STAGE_SHIFT,
        flags_extended: 0,
        path: path.as_bytes().to_vec(),
    }
}

fn init_child(root: &Path, relative: &str, body: &str) -> Oid {
    let path = root.join(relative);
    std::fs::create_dir_all(&path).unwrap();
    let child = Repository::init(&path).unwrap();
    child.config().unwrap().set_str(AUTOCRLF_KEY, AUTOCRLF_DISABLED).unwrap();
    std::fs::write(path.join(CHILD_FILE), body).unwrap();
    let mut index = child.index().unwrap();
    index.add_path(Path::new(CHILD_FILE)).unwrap();
    index.write().unwrap();
    commit(&child, CHILD_COMMIT)
}

fn synthetic_oid(seed: usize) -> Oid {
    Oid::from_str(&format!("{:040x}", seed + 1)).unwrap()
}

fn overflow_path(position: usize) -> String {
    format!("{OVERFLOW_PATH_PREFIX}{position:03}")
}

fn entry_at<'a>(listing: &'a SubmoduleListing, path: &str) -> &'a SubmoduleEntry {
    listing
        .entries
        .iter()
        .find(|entry| entry.path == path)
        .unwrap_or_else(|| panic!("listing has no entry for {path}: {:?}", listing.entries))
}

fn pinned_oid(pin: &SubmodulePin) -> String {
    match pin {
        SubmodulePin::Pinned { oid } => oid.clone(),
        other => panic!("expected a pinned head, got {other:?}"),
    }
}

fn staged_oid(pin: &SubmoduleIndexPin) -> String {
    match pin {
        SubmoduleIndexPin::Staged { oid } => oid.clone(),
        other => panic!("expected a staged index pin, got {other:?}"),
    }
}

fn configured_url(metadata: &SubmoduleMetadata) -> Option<SubmoduleUrl> {
    match metadata {
        SubmoduleMetadata::Configured { url, .. } => url.clone(),
        SubmoduleMetadata::Undeclared => panic!("expected configured metadata"),
    }
}

fn configured_name(metadata: &SubmoduleMetadata) -> String {
    match metadata {
        SubmoduleMetadata::Configured { name, .. } => name.clone(),
        SubmoduleMetadata::Undeclared => panic!("expected configured metadata"),
    }
}

struct Checkout<'a> {
    workdir: &'a str,
    head: &'a SubmoduleHead,
    dirty: &'a SubmoduleDirty,
    matches_head: Option<bool>,
    matches_index: Option<bool>,
}

fn available(checkout: &SubmoduleCheckout) -> Checkout<'_> {
    match checkout {
        SubmoduleCheckout::Available {
            workdir_path,
            head,
            dirty,
            matches_head_pin,
            matches_index_pin,
        } => Checkout {
            workdir: workdir_path,
            head,
            dirty,
            matches_head: *matches_head_pin,
            matches_index: *matches_index_pin,
        },
        other => panic!("expected an available checkout, got {other:?}"),
    }
}

fn head_oid(head: &SubmoduleHead) -> String {
    match head {
        SubmoduleHead::Detached { oid } => oid.clone(),
        SubmoduleHead::Branch { oid, .. } => oid.clone(),
        SubmoduleHead::Unborn => panic!("expected a resolved child head"),
    }
}

fn issue_reasons(listing: &SubmoduleListing, path: Option<&str>) -> Vec<SubmoduleIssueReason> {
    listing
        .issues
        .iter()
        .filter(|issue: &&SubmoduleIssue| issue.path.as_deref() == path)
        .map(|issue| issue.reason)
        .collect()
}

#[test]
fn lists_initialized_and_missing_children_with_declared_metadata() {
    let fixture = Fixture::new();
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    let beta = synthetic_oid(1);
    fixture.declare(&[
        declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL),
        declaration(BETA_NAME, BETA_PATH, SCP_URL),
    ]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.stage_gitlink(BETA_PATH, beta);
    fixture.commit_parent();

    let listing = fixture.list();
    assert!(listing.entries.len() >= MINIMUM_LISTED_ENTRIES);
    assert_eq!(listing.entries.len(), DECLARED_PAIR_COUNT);
    assert!(listing.issues.is_empty(), "unexpected issues: {:?}", listing.issues);
    assert_eq!(listing.truncation, None);

    let alpha_entry = entry_at(&listing, ALPHA_PATH);
    assert_eq!(configured_name(&alpha_entry.metadata), ALPHA_NAME);
    assert_eq!(pinned_oid(&alpha_entry.head_pin), alpha.to_string());
    assert_eq!(staged_oid(&alpha_entry.index_pin), alpha.to_string());
    assert_eq!(alpha_entry.presence, SubmodulePresence::Present);

    let beta_entry = entry_at(&listing, BETA_PATH);
    assert_eq!(configured_name(&beta_entry.metadata), BETA_NAME);
    assert_eq!(pinned_oid(&beta_entry.head_pin), beta.to_string());
    assert_eq!(staged_oid(&beta_entry.index_pin), beta.to_string());
    assert_eq!(beta_entry.presence, SubmodulePresence::Missing);
}

#[test]
fn head_pin_survives_staged_deletion_and_gitmodules_removal() {
    let fixture = Fixture::new();
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();

    let mut index = fixture.parent.index().unwrap();
    index.remove(Path::new(ALPHA_PATH), i32::from(STAGE_MERGED)).unwrap();
    index.remove(Path::new(GITMODULES_FILE), i32::from(STAGE_MERGED)).unwrap();
    index.write().unwrap();
    std::fs::remove_file(fixture.parent_path().join(GITMODULES_FILE)).unwrap();

    let listing = fixture.list();
    assert!(listing.entries.len() >= MINIMUM_LISTED_ENTRIES);
    let entry = entry_at(&listing, ALPHA_PATH);
    assert_eq!(entry.metadata, SubmoduleMetadata::Undeclared);
    assert_eq!(pinned_oid(&entry.head_pin), alpha.to_string());
    assert_eq!(entry.index_pin, SubmoduleIndexPin::Absent);
    assert_eq!(entry.presence, SubmodulePresence::Present);
}

#[test]
fn head_and_index_pins_report_distinct_commits() {
    let fixture = Fixture::new();
    let child_root = fixture.parent_path();
    let first = init_child(&child_root, ALPHA_PATH, CHILD_BODY);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, first);
    fixture.commit_parent();

    let child = Repository::open(child_root.join(ALPHA_PATH)).unwrap();
    std::fs::write(child_root.join(ALPHA_PATH).join(CHILD_FILE), CHILD_BODY_LONGER).unwrap();
    let mut child_index = child.index().unwrap();
    child_index.add_path(Path::new(CHILD_FILE)).unwrap();
    child_index.write().unwrap();
    let second = commit(&child, CHILD_COMMIT);
    assert_ne!(first, second);
    fixture.stage_gitlink(ALPHA_PATH, second);

    let listing = fixture.list();
    assert!(listing.entries.len() >= MINIMUM_LISTED_ENTRIES);
    let entry = entry_at(&listing, ALPHA_PATH);
    assert_eq!(pinned_oid(&entry.head_pin), first.to_string());
    assert_eq!(staged_oid(&entry.index_pin), second.to_string());

    let inspection = fixture.inspect(ALPHA_PATH);
    let checkout = available(&inspection.checkout);
    assert_eq!(head_oid(checkout.head), second.to_string());
    assert_eq!(checkout.dirty, &SubmoduleDirty::Clean);
    assert_eq!(checkout.matches_head, Some(false));
    assert_eq!(checkout.matches_index, Some(true));
}

#[test]
fn conflicted_gitlink_reports_every_stage() {
    let fixture = Fixture::new();
    let merged = synthetic_oid(10);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, merged);
    fixture.commit_parent();

    let base = synthetic_oid(11);
    let ours = synthetic_oid(12);
    let theirs = synthetic_oid(13);
    let mut index = fixture.parent.index().unwrap();
    index.remove(Path::new(ALPHA_PATH), i32::from(STAGE_MERGED)).unwrap();
    index.add(&gitlink_entry(ALPHA_PATH, base, STAGE_BASE)).unwrap();
    index.add(&gitlink_entry(ALPHA_PATH, ours, STAGE_OURS)).unwrap();
    index.add(&gitlink_entry(ALPHA_PATH, theirs, STAGE_THEIRS)).unwrap();
    index.write().unwrap();

    let listing = fixture.list();
    assert!(listing.entries.len() >= MINIMUM_LISTED_ENTRIES);
    let entry = entry_at(&listing, ALPHA_PATH);
    assert_eq!(pinned_oid(&entry.head_pin), merged.to_string());
    assert_eq!(
        entry.index_pin,
        SubmoduleIndexPin::Conflicted {
            base: Some(base.to_string()),
            ours: Some(ours.to_string()),
            theirs: Some(theirs.to_string()),
        }
    );
}

#[test]
fn undeclared_contained_repository_is_neither_listed_nor_inspectable() {
    let fixture = Fixture::new();
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    init_child(&fixture.parent_path(), CONTAINED_PATH, CHILD_BODY);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();

    let listing = fixture.list();
    assert!(listing.entries.len() >= MINIMUM_LISTED_ENTRIES);
    assert!(listing.entries.iter().all(|entry| entry.path != CONTAINED_PATH));

    let refused =
        git_engine::inspect_submodule(&fixture.parent_argument(), CONTAINED_PATH, || Ok(()));
    assert!(matches!(refused, Err(Error::Validation { .. })), "got {refused:?}");
}

#[test]
fn uninitialized_children_report_empty_and_not_a_repository() {
    let fixture = Fixture::new();
    let empty_path = ALPHA_PATH;
    let filled_path = BETA_PATH;
    std::fs::create_dir_all(fixture.parent_path().join(empty_path)).unwrap();
    write_file(&fixture.parent_path().join(filled_path), CHILD_FILE, CHILD_BODY);
    fixture.declare(&[
        declaration(ALPHA_NAME, empty_path, HTTPS_URL),
        declaration(BETA_NAME, filled_path, HTTPS_URL),
    ]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(empty_path, synthetic_oid(20));
    fixture.stage_gitlink(filled_path, synthetic_oid(21));
    fixture.commit_parent();

    let listing = fixture.list();
    assert_eq!(listing.entries.len(), DECLARED_PAIR_COUNT);
    assert_eq!(entry_at(&listing, empty_path).presence, SubmodulePresence::Empty);
    assert_eq!(entry_at(&listing, filled_path).presence, SubmodulePresence::NotARepository);

    assert_eq!(fixture.inspect(empty_path).checkout, SubmoduleCheckout::NotARepository);
    assert_eq!(fixture.inspect(filled_path).checkout, SubmoduleCheckout::NotARepository);
}

#[test]
fn missing_child_inspection_reports_missing_checkout() {
    let fixture = Fixture::new();
    fixture.declare(&[declaration(BETA_NAME, BETA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(BETA_PATH, synthetic_oid(30));
    fixture.commit_parent();

    let inspection = fixture.inspect(BETA_PATH);
    assert_eq!(inspection.entry.presence, SubmodulePresence::Missing);
    assert_eq!(inspection.checkout, SubmoduleCheckout::Missing);
}

#[test]
fn clean_child_reports_branch_head_and_matching_pins() {
    let fixture = Fixture::new();
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();

    let child = Repository::open(fixture.parent_path().join(ALPHA_PATH)).unwrap();
    let expected_branch = child.head().unwrap().shorthand().unwrap().to_string();
    assert!(!expected_branch.is_empty());

    let inspection = fixture.inspect(ALPHA_PATH);
    let checkout = available(&inspection.checkout);
    assert_eq!(
        checkout.head,
        &SubmoduleHead::Branch { name: expected_branch, oid: alpha.to_string() }
    );
    assert_eq!(checkout.dirty, &SubmoduleDirty::Clean);
    assert_eq!(checkout.matches_head, Some(true));
    assert_eq!(checkout.matches_index, Some(true));
    assert!(Path::new(checkout.workdir).ends_with(ALPHA_PATH));
}

#[test]
fn detached_child_head_is_reported_against_the_parent_pin() {
    let fixture = Fixture::new();
    let child_root = fixture.parent_path().join(ALPHA_PATH);
    let first = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    let child = Repository::open(&child_root).unwrap();
    let second = commit(&child, CHILD_COMMIT);
    assert_ne!(first, second);

    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, second);
    fixture.commit_parent();

    child.set_head_detached(first).unwrap();

    let inspection = fixture.inspect(ALPHA_PATH);
    let checkout = available(&inspection.checkout);
    assert_eq!(checkout.head, &SubmoduleHead::Detached { oid: first.to_string() });
    assert_eq!(checkout.dirty, &SubmoduleDirty::Clean);
    assert_eq!(checkout.matches_head, Some(false));
    assert_eq!(checkout.matches_index, Some(false));
}

#[test]
fn dirty_child_reports_modified_and_untracked_counts() {
    let fixture = Fixture::new();
    let child_root = fixture.parent_path().join(ALPHA_PATH);
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();

    std::fs::write(child_root.join(CHILD_FILE), CHILD_BODY_LONGER).unwrap();
    std::fs::write(child_root.join(UNTRACKED_FILE), UNTRACKED_BODY).unwrap();

    let inspection = fixture.inspect(ALPHA_PATH);
    assert_eq!(
        available(&inspection.checkout).dirty,
        &SubmoduleDirty::Dirty {
            modified: ONE_FINDING,
            staged: NO_FINDINGS,
            untracked: ONE_FINDING,
            truncated: false,
        }
    );
}

const CONTENT_FILTER_WORKER_ENV: &str = "GV_SUBMODULE_CONTENT_FILTER_WORKER";
const CONTENT_FILTER_WORKER_VALUE: &str = "1";
const CONTENT_FILTER_TEST_NAME: &str =
    "submodules::unreadable_child_content_filter_config_is_reported";
const GLOBAL_CONFIG_FILE: &str = ".gitconfig";
const CONTENT_FILTER_KEYS: [&str; 2] = [AUTOCRLF_KEY, EOL_KEY];

#[test]
fn unreadable_child_content_filter_config_is_reported() {
    if std::env::var(CONTENT_FILTER_WORKER_ENV).as_deref() == Ok(CONTENT_FILTER_WORKER_VALUE) {
        report_unreadable_content_filter_config();
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", CONTENT_FILTER_TEST_NAME, "--test-threads=1"])
        .env(CONTENT_FILTER_WORKER_ENV, CONTENT_FILTER_WORKER_VALUE)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}{}", String::from_utf8_lossy(&output.stderr));
    assert!(stdout.contains(&format!("test {CONTENT_FILTER_TEST_NAME} ... ok")), "{stdout}");
}

fn report_unreadable_content_filter_config() {
    let mut reported = 0;
    for key in CONTENT_FILTER_KEYS {
        let fixture = Fixture::new();
        let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
        fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
        fixture.stage_gitmodules();
        fixture.stage_gitlink(ALPHA_PATH, alpha);
        fixture.commit_parent();
        Repository::open(fixture.parent_path().join(ALPHA_PATH))
            .unwrap()
            .config()
            .unwrap()
            .open_level(ConfigLevel::Local)
            .unwrap()
            .remove(AUTOCRLF_KEY)
            .unwrap();

        let global = tempfile::tempdir().unwrap();
        let mut config =
            format!("[core]\n\t{} = ", key.strip_prefix(CORE_KEY_PREFIX).unwrap()).into_bytes();
        config.extend_from_slice(INVALID_FILTER_VALUE);
        config.push(b'\n');
        std::fs::write(global.path().join(GLOBAL_CONFIG_FILE), config).unwrap();
        unsafe {
            git2::opts::set_search_path(ConfigLevel::Global, global.path()).unwrap();
        }
        let result =
            git_engine::inspect_submodule(&fixture.parent_argument(), ALPHA_PATH, || Ok(()));
        unsafe {
            git2::opts::set_search_path(ConfigLevel::Global, NO_CONFIG_SEARCH_PATH).unwrap();
        }
        let error = result.unwrap_err();
        assert!(
            matches!(error, Error::Git { operation: "submodule_content_filter_config", .. }),
            "{key}: {error:?}"
        );
        reported += 1;
    }
    assert_eq!(reported, CONTENT_FILTER_KEYS.len());
}

#[test]
fn staged_child_change_is_reported_without_worktree_noise() {
    let fixture = Fixture::new();
    let child_root = fixture.parent_path().join(ALPHA_PATH);
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();

    let child = Repository::open(&child_root).unwrap();
    std::fs::write(child_root.join(CHILD_FILE), CHILD_BODY_LONGER).unwrap();
    let mut child_index = child.index().unwrap();
    child_index.add_path(Path::new(CHILD_FILE)).unwrap();
    child_index.write().unwrap();

    let inspection = fixture.inspect(ALPHA_PATH);
    assert_eq!(
        available(&inspection.checkout).dirty,
        &SubmoduleDirty::Dirty {
            modified: NO_FINDINGS,
            staged: ONE_FINDING,
            untracked: NO_FINDINGS,
            truncated: false,
        }
    );
}

#[test]
fn nested_slash_paths_are_listed_and_inspectable() {
    let fixture = Fixture::new();
    let deep = init_child(&fixture.parent_path(), DEEP_PATH, CHILD_BODY);
    fixture.declare(&[declaration(DEEP_NAME, DEEP_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(DEEP_PATH, deep);
    fixture.commit_parent();

    let listing = fixture.list();
    assert!(listing.entries.len() >= MINIMUM_LISTED_ENTRIES);
    let entry = entry_at(&listing, DEEP_PATH);
    assert_eq!(entry.presence, SubmodulePresence::Present);
    assert_eq!(pinned_oid(&entry.head_pin), deep.to_string());

    let inspection = fixture.inspect(DEEP_PATH);
    assert_eq!(inspection.entry.path, DEEP_PATH);
    assert_eq!(head_oid(available(&inspection.checkout).head), deep.to_string());

    let trailing = format!("{DEEP_PATH}/");
    assert_eq!(fixture.inspect(&trailing).entry.path, DEEP_PATH);
}

#[test]
fn standard_gitfile_layout_resolves_to_an_available_checkout() {
    let fixture = Fixture::new();
    let child_root = fixture.parent_path().join(DELTA_PATH);
    let delta = init_child(&fixture.parent_path(), DELTA_PATH, CHILD_BODY);

    let modules = fixture.parent_path().join(MODULES_DIRECTORY);
    std::fs::create_dir_all(&modules).unwrap();
    let relocated = modules.join(DELTA_NAME);
    std::fs::rename(child_root.join(GIT_MARKER), &relocated).unwrap();
    let mut config = git2::Config::open(&relocated.join(CONFIG_FILE)).unwrap();
    config.set_str(WORKTREE_KEY, &format!("{DELTA_WORKTREE_PREFIX}{DELTA_PATH}")).unwrap();
    std::fs::write(
        child_root.join(GIT_MARKER),
        format!("{GITDIR_PREFIX}{DELTA_GITDIR_PREFIX}{MODULES_DIRECTORY}/{DELTA_NAME}\n"),
    )
    .unwrap();

    fixture.declare(&[declaration(DELTA_NAME, DELTA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(DELTA_PATH, delta);
    fixture.commit_parent();

    let listing = fixture.list();
    assert!(listing.entries.len() >= MINIMUM_LISTED_ENTRIES);
    assert_eq!(entry_at(&listing, DELTA_PATH).presence, SubmodulePresence::Present);

    let inspection = fixture.inspect(DELTA_PATH);
    let checkout = available(&inspection.checkout);
    assert_eq!(head_oid(checkout.head), delta.to_string());
    assert_eq!(checkout.matches_head, Some(true));
    assert!(Path::new(checkout.workdir).ends_with(DELTA_PATH));
}

#[test]
fn child_gitdir_outside_the_repository_is_refused() {
    let fixture = Fixture::new();
    let escape_root = fixture.outside_path();
    let escape = init_child(&escape_root, GAMMA_NAME, CHILD_BODY);
    assert!(!escape.is_zero());

    let child_root = fixture.parent_path().join(GAMMA_PATH);
    std::fs::create_dir_all(&child_root).unwrap();
    std::fs::write(child_root.join(CHILD_FILE), CHILD_BODY).unwrap();
    let target = escape_root.join(GAMMA_NAME).join(GIT_MARKER);
    std::fs::write(
        child_root.join(GIT_MARKER),
        format!("{GITDIR_PREFIX}{}\n", target.to_string_lossy()),
    )
    .unwrap();

    fixture.declare(&[declaration(GAMMA_NAME, GAMMA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(GAMMA_PATH, synthetic_oid(40));
    fixture.commit_parent();

    let listing = fixture.list();
    assert!(listing.entries.len() >= MINIMUM_LISTED_ENTRIES);
    assert_eq!(entry_at(&listing, GAMMA_PATH).presence, SubmodulePresence::Present);

    assert_eq!(
        fixture.inspect(GAMMA_PATH).checkout,
        SubmoduleCheckout::Refused { reason: SubmoduleRefusal::GitdirEscapesRepository }
    );
}

#[test]
fn child_gitdir_under_parent_gitdir_outside_modules_is_refused() {
    let fixture = Fixture::new();
    let child_root = fixture.parent_path().join(GAMMA_PATH);
    std::fs::create_dir_all(&child_root).unwrap();
    std::fs::write(
        child_root.join(GIT_MARKER),
        format!("{GITDIR_PREFIX}{}\n", fixture.parent.path().join("objects").display()),
    )
    .unwrap();
    fixture.declare(&[declaration(GAMMA_NAME, GAMMA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(GAMMA_PATH, synthetic_oid(40));
    fixture.commit_parent();

    assert_eq!(
        fixture.inspect(GAMMA_PATH).checkout,
        SubmoduleCheckout::Refused { reason: SubmoduleRefusal::GitdirEscapesRepository }
    );
}

#[cfg(unix)]
#[test]
fn symlinked_child_directory_is_refused() {
    let fixture = Fixture::new();
    let real = init_child(&fixture.parent_path(), CONTAINED_PATH, CHILD_BODY);
    assert!(!real.is_zero());
    std::fs::create_dir_all(fixture.parent_path().join(ALPHA_PARENT)).unwrap();
    std::os::unix::fs::symlink(
        fixture.parent_path().join(CONTAINED_PATH),
        fixture.parent_path().join(ALPHA_PATH),
    )
    .unwrap();

    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, real);
    fixture.commit_parent();

    let listing = fixture.list();
    assert!(listing.entries.len() >= MINIMUM_LISTED_ENTRIES);
    assert_eq!(
        entry_at(&listing, ALPHA_PATH).presence,
        SubmodulePresence::Refused { reason: SubmoduleRefusal::PathIsSymlink }
    );
    assert_eq!(
        fixture.inspect(ALPHA_PATH).checkout,
        SubmoduleCheckout::Refused { reason: SubmoduleRefusal::PathIsSymlink }
    );
}

#[cfg(unix)]
#[test]
fn symlinked_intermediate_component_is_refused() {
    let fixture = Fixture::new();
    let real_parent = fixture.parent_path().join(REAL_DIRECTORY);
    std::fs::create_dir_all(&real_parent).unwrap();
    let real = init_child(&real_parent, DEEP_NAME, CHILD_BODY);
    std::os::unix::fs::symlink(&real_parent, fixture.parent_path().join(LINK_DIRECTORY)).unwrap();

    let linked_path = format!("{LINK_DIRECTORY}/{DEEP_NAME}");
    fixture.declare(&[declaration(DEEP_NAME, &linked_path, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(&linked_path, real);
    fixture.commit_parent();

    let listing = fixture.list();
    assert!(listing.entries.len() >= MINIMUM_LISTED_ENTRIES);
    assert_eq!(
        entry_at(&listing, &linked_path).presence,
        SubmodulePresence::Refused { reason: SubmoduleRefusal::PathEscapesWorktree }
    );
}

#[cfg(unix)]
#[test]
fn symlinked_child_gitdir_is_refused() {
    let fixture = Fixture::new();
    let real = init_child(&fixture.outside_path(), GAMMA_NAME, CHILD_BODY);
    assert!(!real.is_zero());

    let child_root = fixture.parent_path().join(GAMMA_PATH);
    std::fs::create_dir_all(&child_root).unwrap();
    std::fs::write(child_root.join(CHILD_FILE), CHILD_BODY).unwrap();
    std::os::unix::fs::symlink(
        fixture.outside_path().join(GAMMA_NAME).join(GIT_MARKER),
        child_root.join(GIT_MARKER),
    )
    .unwrap();

    fixture.declare(&[declaration(GAMMA_NAME, GAMMA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(GAMMA_PATH, synthetic_oid(50));
    fixture.commit_parent();

    let listing = fixture.list();
    assert!(listing.entries.len() >= MINIMUM_LISTED_ENTRIES);
    assert_eq!(
        entry_at(&listing, GAMMA_PATH).presence,
        SubmodulePresence::Refused { reason: SubmoduleRefusal::GitdirIsSymlink }
    );
    assert_eq!(
        fixture.inspect(GAMMA_PATH).checkout,
        SubmoduleCheckout::Refused { reason: SubmoduleRefusal::GitdirIsSymlink }
    );
}

#[cfg(unix)]
#[test]
fn symlinked_gitmodules_is_reported_and_never_parsed() {
    let fixture = Fixture::new();
    write_gitmodules(&fixture.outside_path(), &[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    let hidden = fixture.outside_path().join(PLANTED_GITMODULES);
    std::fs::rename(fixture.outside_path().join(GITMODULES_FILE), &hidden).unwrap();
    std::os::unix::fs::symlink(&hidden, fixture.parent_path().join(GITMODULES_FILE)).unwrap();

    fixture.stage_gitlink(BETA_PATH, synthetic_oid(60));
    fixture.commit_parent();

    let listing = fixture.list();
    assert!(listing.issues.len() >= MINIMUM_REPORTED_ISSUES);
    assert!(issue_reasons(&listing, None).contains(&SubmoduleIssueReason::GitmodulesIsSymlink));
    assert!(listing.entries.len() >= MINIMUM_LISTED_ENTRIES);
    assert_eq!(entry_at(&listing, BETA_PATH).metadata, SubmoduleMetadata::Undeclared);
    assert!(listing.entries.iter().all(|entry| entry.path != ALPHA_PATH));
}

#[test]
fn declared_urls_drop_userinfo_query_and_fragment() {
    let fixture = Fixture::new();
    fixture.declare(&[
        declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL),
        declaration(BETA_NAME, BETA_PATH, SCP_URL),
        declaration(GAMMA_NAME, GAMMA_PATH, RELATIVE_URL),
    ]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, synthetic_oid(70));
    fixture.stage_gitlink(BETA_PATH, synthetic_oid(71));
    fixture.stage_gitlink(GAMMA_PATH, synthetic_oid(72));
    fixture.commit_parent();

    let listing = fixture.list();
    assert_eq!(listing.entries.len(), DECLARED_TRIPLE_COUNT);
    assert!(listing.issues.is_empty(), "unexpected issues: {:?}", listing.issues);

    let https = configured_url(&entry_at(&listing, ALPHA_PATH).metadata).unwrap();
    assert_eq!(https.display, HTTPS_DISPLAY);
    assert_eq!(https.scheme, SubmoduleUrlScheme::Https);
    assert!(https.redacted);
    assert!(!https.display.contains(SECRET_FRAGMENT));
    assert!(!https.display.contains(USERINFO_MARKER));
    assert!(!https.display.contains(QUERY_MARKER));
    assert!(!https.display.contains(FRAGMENT_MARKER));

    let scp = configured_url(&entry_at(&listing, BETA_PATH).metadata).unwrap();
    assert_eq!(scp.display, SCP_DISPLAY);
    assert_eq!(scp.scheme, SubmoduleUrlScheme::ScpLike);
    assert!(scp.redacted);
    assert!(!scp.display.contains(USERINFO_MARKER));

    let relative = configured_url(&entry_at(&listing, GAMMA_PATH).metadata).unwrap();
    assert_eq!(relative.display, RELATIVE_URL);
    assert_eq!(relative.scheme, SubmoduleUrlScheme::Relative);
    assert!(!relative.redacted);
}

#[test]
fn unsupported_url_form_is_reported_without_metadata() {
    let fixture = Fixture::new();
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, UNSUPPORTED_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, synthetic_oid(80));
    fixture.commit_parent();

    let listing = fixture.list();
    assert!(listing.issues.len() >= MINIMUM_REPORTED_ISSUES);
    assert!(
        issue_reasons(&listing, Some(ALPHA_PATH))
            .contains(&SubmoduleIssueReason::UrlUnsupportedForm)
    );
    assert_eq!(configured_url(&entry_at(&listing, ALPHA_PATH).metadata), None);
}

#[test]
fn escaping_and_duplicate_declarations_are_reported_and_dropped() {
    let fixture = Fixture::new();
    fixture.declare(&[
        declaration(ESCAPING_NAME, ESCAPING_PATH, HTTPS_URL),
        declaration(DOTGIT_NAME, DOTGIT_PATH, HTTPS_URL),
        declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL),
        declaration(ALPHA_ALIAS_NAME, ALPHA_PATH, HTTPS_URL),
    ]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, synthetic_oid(90));
    fixture.commit_parent();

    let listing = fixture.list();
    assert!(listing.issues.len() >= MINIMUM_REPORTED_ISSUES);
    assert_eq!(
        issue_reasons(&listing, None)
            .iter()
            .filter(|reason| **reason == SubmoduleIssueReason::PathRejected)
            .count(),
        REJECTED_DECLARATION_COUNT
    );
    assert!(
        issue_reasons(&listing, Some(ALPHA_PATH)).contains(&SubmoduleIssueReason::DuplicatePath)
    );
    assert_eq!(listing.entries.len(), SINGLE_ENTRY_COUNT);
    assert_eq!(configured_name(&entry_at(&listing, ALPHA_PATH).metadata), ALPHA_NAME);
}

#[test]
fn overlong_declared_path_is_reported_as_too_long() {
    let fixture = Fixture::new();
    let overlong = OVERLONG_PATH_CHARACTER.repeat(OVERLONG_PATH_BYTES);
    fixture.declare(&[
        declaration(OVERLONG_NAME, &overlong, HTTPS_URL),
        declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL),
    ]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, synthetic_oid(100));
    fixture.commit_parent();

    let listing = fixture.list();
    assert!(listing.issues.len() >= MINIMUM_REPORTED_ISSUES);
    assert!(issue_reasons(&listing, None).contains(&SubmoduleIssueReason::PathTooLong));
    assert_eq!(listing.entries.len(), SINGLE_ENTRY_COUNT);
    assert!(listing.entries.iter().all(|entry| entry.path != overlong));
}

#[test]
fn malformed_gitmodules_is_reported_and_stops_declaration_parsing() {
    let fixture = Fixture::new();
    std::fs::write(
        fixture.parent_path().join(GITMODULES_FILE),
        format!("[submodule \"{ALPHA_NAME}\"\n\tpath = {ALPHA_PATH}\n"),
    )
    .unwrap();
    fixture.stage_gitlink(ALPHA_PATH, synthetic_oid(110));
    fixture.commit_parent();

    let listing = fixture.list();
    assert!(listing.issues.len() >= MINIMUM_REPORTED_ISSUES);
    assert!(issue_reasons(&listing, None).contains(&SubmoduleIssueReason::GitmodulesMalformed));
    assert!(listing.entries.len() >= MINIMUM_LISTED_ENTRIES);
    assert_eq!(entry_at(&listing, ALPHA_PATH).metadata, SubmoduleMetadata::Undeclared);
}

#[test]
fn unborn_parent_head_reports_an_unborn_pin() {
    let fixture = Fixture::new();
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    let pin = synthetic_oid(120);
    fixture.stage_gitlink(ALPHA_PATH, pin);

    let listing = fixture.list();
    assert!(listing.entries.len() >= MINIMUM_LISTED_ENTRIES);
    let entry = entry_at(&listing, ALPHA_PATH);
    assert_eq!(entry.head_pin, SubmodulePin::Unborn);
    assert_eq!(staged_oid(&entry.index_pin), pin.to_string());
}

#[test]
fn entry_discovery_is_bounded_and_reports_truncation() {
    let fixture = Fixture::new();
    fixture.commit_parent();

    let mut index = fixture.parent.index().unwrap();
    for position in 0..OVERFLOW_GITLINK_COUNT {
        let path = overflow_path(position);
        index.add(&gitlink_entry(&path, synthetic_oid(1_000 + position), STAGE_MERGED)).unwrap();
    }
    index.write().unwrap();

    let listing = fixture.list();
    assert_eq!(listing.entries.len(), MAX_SUBMODULE_ENTRIES);
    assert!(listing.truncation.is_some(), "expected a truncation reason");
    assert!(listing.entries.iter().any(|entry| entry.path == overflow_path(0)));
    assert!(
        listing.entries.iter().all(|entry| entry.path != overflow_path(OVERFLOW_GITLINK_COUNT - 1))
    );
    assert!(
        listing
            .entries
            .iter()
            .all(|entry| matches!(entry.index_pin, SubmoduleIndexPin::Staged { .. }))
    );
}

#[test]
fn checkpoint_cancellation_propagates_from_both_entry_points() {
    let fixture = Fixture::new();
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();

    let listed = git_engine::list_submodules(&fixture.parent_argument(), || Err(cancelled_job()));
    assert!(matches!(listed, Err(Error::JobCancelled { .. })), "got {listed:?}");

    let inspected = git_engine::inspect_submodule(&fixture.parent_argument(), ALPHA_PATH, || {
        Err(cancelled_job())
    });
    assert!(matches!(inspected, Err(Error::JobCancelled { .. })), "got {inspected:?}");
}

#[test]
fn checkpoint_is_polled_repeatedly_and_can_cancel_mid_scan() {
    let fixture = Fixture::new();
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();

    let calls = Cell::new(0usize);
    let listing = git_engine::list_submodules(&fixture.parent_argument(), || {
        calls.set(calls.get() + 1);
        Ok(())
    })
    .unwrap();
    assert!(listing.entries.len() >= MINIMUM_LISTED_ENTRIES);
    assert!(
        calls.get() >= MINIMUM_CHECKPOINT_CALLS,
        "checkpoint polled only {} times",
        calls.get()
    );

    let budget = Cell::new(0usize);
    let cancelled = git_engine::inspect_submodule(&fixture.parent_argument(), ALPHA_PATH, || {
        budget.set(budget.get() + 1);
        if budget.get() > CANCEL_AFTER_CALLS {
            return Err(cancelled_job());
        }
        Ok(())
    });
    assert!(matches!(cancelled, Err(Error::JobCancelled { .. })), "got {cancelled:?}");
}

#[test]
fn discovery_leaves_the_parent_index_and_the_child_untouched() {
    let fixture = Fixture::new();
    let child_root = fixture.parent_path().join(ALPHA_PATH);
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();

    let parent_index = fixture.parent_path().join(GIT_MARKER).join(INDEX_FILE);
    let child_index = child_root.join(GIT_MARKER).join(INDEX_FILE);
    let parent_before = std::fs::read(&parent_index).unwrap();
    let child_before = std::fs::read(&child_index).unwrap();
    let gitmodules_before = std::fs::read(fixture.parent_path().join(GITMODULES_FILE)).unwrap();
    let child_head_before = Repository::open(&child_root).unwrap().head().unwrap().target();
    assert!(!parent_before.is_empty());
    assert!(!child_before.is_empty());

    let listing = fixture.list();
    assert!(listing.entries.len() >= MINIMUM_LISTED_ENTRIES);
    let inspection = fixture.inspect(ALPHA_PATH);
    assert_eq!(available(&inspection.checkout).dirty, &SubmoduleDirty::Clean);

    assert_eq!(std::fs::read(&parent_index).unwrap(), parent_before);
    assert_eq!(std::fs::read(&child_index).unwrap(), child_before);
    assert_eq!(
        std::fs::read(fixture.parent_path().join(GITMODULES_FILE)).unwrap(),
        gitmodules_before
    );
    assert_eq!(Repository::open(&child_root).unwrap().head().unwrap().target(), child_head_before);
}

#[test]
fn linked_parent_worktree_lists_the_same_declarations() {
    let fixture = Fixture::new();
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();

    let linked_path = fixture.root().join(LINKED_DIRECTORY);
    let options = WorktreeAddOptions::new();
    fixture.parent.worktree(LINKED_WORKTREE_NAME, &linked_path, Some(&options)).unwrap();
    assert!(linked_path.join(GITMODULES_FILE).is_file());

    let listing = git_engine::list_submodules(&linked_path.to_string_lossy(), || Ok(())).unwrap();
    assert!(listing.entries.len() >= MINIMUM_LISTED_ENTRIES);
    let entry = entry_at(&listing, ALPHA_PATH);
    assert_eq!(configured_name(&entry.metadata), ALPHA_NAME);
    assert_eq!(pinned_oid(&entry.head_pin), alpha.to_string());
    assert_eq!(staged_oid(&entry.index_pin), alpha.to_string());
    assert!(
        matches!(entry.presence, SubmodulePresence::Missing | SubmodulePresence::Empty),
        "linked worktree should not materialise the child, got {:?}",
        entry.presence
    );
}

#[test]
fn init_submodule_configures_declared_submodule_locally() {
    let fixture = Fixture::new();
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();

    git_engine::init_submodule(&fixture.parent_argument(), ALPHA_PATH).unwrap();

    let key = format!("submodule.{ALPHA_NAME}.url");
    let configured_url = fixture.parent.config().unwrap().get_string(&key).unwrap();
    assert_eq!(configured_url, HTTPS_URL);
}

#[test]
fn init_submodule_rejects_path_not_declared_in_gitmodules() {
    let fixture = Fixture::new();
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();

    let result = git_engine::init_submodule(&fixture.parent_argument(), BETA_PATH);
    assert!(matches!(result, Err(Error::Validation { .. })), "got {result:?}");
}

#[test]
fn sync_submodule_url_writes_local_config() {
    let fixture = Fixture::new();
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();

    git_engine::sync_submodule_url(&fixture.parent_argument(), ALPHA_PATH).unwrap();

    let key = format!("submodule.{ALPHA_NAME}.url");
    let configured = fixture.parent.config().unwrap().get_string(&key).unwrap();
    assert_eq!(configured, HTTPS_URL);
}

#[test]
fn sync_submodule_url_rejects_path_not_declared_in_gitmodules() {
    let fixture = Fixture::new();
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();

    let result = git_engine::sync_submodule_url(&fixture.parent_argument(), BETA_PATH);
    assert!(matches!(result, Err(Error::Validation { .. })), "got {result:?}");
}

#[test]
fn update_submodule_attempts_anonymous_https_before_requesting_credentials() {
    let fixture = Fixture::new();
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, UNREACHABLE_HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();
    std::fs::remove_dir_all(fixture.parent_path().join(ALPHA_PATH)).unwrap();
    git_engine::init_submodule(&fixture.parent_argument(), ALPHA_PATH).unwrap();

    struct MissingCredentials(AtomicUsize);
    impl git_engine::CredentialSource for MissingCredentials {
        fn credential(
            &self,
            request: &git_engine::CredentialRequest,
        ) -> Result<git_engine::GitCredential, Error> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Err(Error::MissingCredential {
                host: request.remote().host().to_owned(),
                username: None,
            })
        }
    }
    let credentials = MissingCredentials(AtomicUsize::new(0));
    let result = git_engine::update_submodule_with_credentials(
        &fixture.parent_argument(),
        ALPHA_PATH,
        None,
        &credentials,
        |_| Ok(()),
    );
    assert!(matches!(result, Err(Error::Transport { .. })), "got {result:?}");
    assert_eq!(credentials.0.load(Ordering::SeqCst), 0);
}

#[test]
fn update_submodule_to_recorded_commit_rejects_path_not_declared_in_gitmodules() {
    let fixture = Fixture::new();
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();

    let result = git_engine::update_submodule_to_recorded_commit(
        &fixture.parent_argument(),
        BETA_PATH,
        None,
        || Ok(()),
    );
    assert!(matches!(result, Err(Error::Validation { .. })), "got {result:?}");
}

#[test]
fn update_submodule_to_recorded_commit_checks_out_local_target() {
    let fixture = Fixture::new();
    init_child(fixture.root(), ORIGIN_PATH, CHILD_BODY);
    let origin_argument = fixture.root().join(ORIGIN_PATH).to_string_lossy().to_string();

    let mut submodule =
        fixture.parent.submodule(&origin_argument, Path::new(UPDATED_PATH), true).unwrap();
    std::fs::remove_dir_all(fixture.parent_path().join(UPDATED_PATH)).unwrap();
    Repository::clone(&origin_argument, fixture.parent_path().join(UPDATED_PATH)).unwrap();
    submodule.add_to_index(false).unwrap();
    submodule.add_finalize().unwrap();
    fixture.commit_parent();

    git_engine::update_submodule_to_recorded_commit(
        &fixture.parent_argument(),
        UPDATED_PATH,
        None,
        || Ok(()),
    )
    .unwrap();

    assert!(fixture.parent_path().join(UPDATED_PATH).join(CHILD_FILE).exists());
}

#[test]
fn bound_submodule_update_clones_from_authorized_source_after_alias_changes() {
    let fixture = Fixture::new();
    let recorded = init_child(fixture.root(), ORIGIN_PATH, CHILD_BODY);
    let alternate = init_child(fixture.root(), ALTERNATE_ORIGIN_PATH, CHILD_BODY_LONGER);
    let source = fixture.root().join(ORIGIN_PATH).canonicalize().unwrap();
    let alias = fixture.root().join(SOURCE_ALIAS_PATH);
    std::os::unix::fs::symlink(&source, &alias).unwrap();
    let alias_url = alias.to_str().unwrap();
    let mut submodule = fixture.parent.submodule(alias_url, Path::new(UPDATED_PATH), true).unwrap();
    std::fs::remove_dir_all(fixture.parent_path().join(UPDATED_PATH)).unwrap();
    Repository::clone(alias_url, fixture.parent_path().join(UPDATED_PATH)).unwrap();
    submodule.add_to_index(false).unwrap();
    submodule.add_finalize().unwrap();
    fixture.commit_parent();
    std::fs::remove_dir_all(fixture.parent_path().join(UPDATED_PATH)).unwrap();
    std::fs::remove_file(&alias).unwrap();
    std::os::unix::fs::symlink(fixture.root().join(ALTERNATE_ORIGIN_PATH), &alias).unwrap();

    git_engine::update_submodule_to_recorded_commit(
        &fixture.parent_argument(),
        UPDATED_PATH,
        Some(source.to_str().unwrap()),
        || Ok(()),
    )
    .unwrap();

    let child = Repository::open(fixture.parent_path().join(UPDATED_PATH)).unwrap();
    assert_eq!(child.head().unwrap().target(), Some(recorded));
    assert!(child.find_commit(alternate).is_err());
}

fn setup_bound_submodule(fixture: &Fixture, source: &str) -> Oid {
    let mut submodule = fixture.parent.submodule(source, Path::new(UPDATED_PATH), true).unwrap();
    std::fs::remove_dir_all(fixture.parent_path().join(UPDATED_PATH)).unwrap();
    Repository::clone(source, fixture.parent_path().join(UPDATED_PATH)).unwrap();
    submodule.add_to_index(false).unwrap();
    submodule.add_finalize().unwrap();
    fixture.commit_parent();
    Repository::open(fixture.parent_path().join(UPDATED_PATH))
        .unwrap()
        .head()
        .unwrap()
        .target()
        .unwrap()
}

fn configure_source_rewrite(repository: &Repository, source: &str, alternate: &str) {
    repository
        .config()
        .unwrap()
        .set_str(&format!("url.{alternate}{INSTEAD_OF_SUFFIX}"), source)
        .unwrap();
}

fn advance_recorded_submodule_commit(fixture: &Fixture, source: &Path) -> Oid {
    let source_repo = Repository::open(source).unwrap();
    write_file(source, CHILD_FILE, CHILD_BODY_LONGER);
    let mut source_index = source_repo.index().unwrap();
    source_index.add_path(Path::new(CHILD_FILE)).unwrap();
    source_index.write().unwrap();
    let recorded = commit(&source_repo, CHILD_COMMIT);
    let mut parent_index = fixture.parent.index().unwrap();
    let mut entry = parent_index.get_path(Path::new(UPDATED_PATH), 0).unwrap();
    entry.id = recorded;
    parent_index.add(&entry).unwrap();
    parent_index.write().unwrap();
    fixture.commit_parent();
    recorded
}

fn git_directory_bytes(root: &Path) -> BTreeMap<PathBuf, Option<Vec<u8>>> {
    let mut entries = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in std::fs::read_dir(&directory).unwrap() {
            let path = entry.unwrap().path();
            let relative = path.strip_prefix(root).unwrap().to_path_buf();
            if path.is_dir() {
                entries.insert(relative, None);
                pending.push(path);
            } else {
                entries.insert(relative, Some(std::fs::read(path).unwrap()));
            }
        }
    }
    entries
}

#[test]
fn submodule_update_refuses_external_gitfile_without_changing_external_gitdir() {
    for bound in [true, false] {
        let fixture = Fixture::new();
        init_child(fixture.root(), ORIGIN_PATH, CHILD_BODY);
        init_child(fixture.root(), ALTERNATE_ORIGIN_PATH, CHILD_BODY_LONGER);
        let source = fixture.root().join(ORIGIN_PATH).canonicalize().unwrap();
        let source_url = source.to_str().unwrap();
        setup_bound_submodule(&fixture, source_url);
        advance_recorded_submodule_commit(&fixture, &source);
        let external_gitdir = fixture.root().join(ALTERNATE_ORIGIN_PATH).join(GIT_MARKER);
        let child_gitdir = fixture.parent_path().join(UPDATED_PATH).join(GIT_MARKER);
        std::fs::remove_dir_all(&child_gitdir).unwrap();
        std::fs::write(&child_gitdir, format!("{GITDIR_PREFIX}{}\n", external_gitdir.display()))
            .unwrap();
        let before = git_directory_bytes(&external_gitdir);
        assert!(!before.is_empty());

        let result = git_engine::update_submodule_to_recorded_commit(
            &fixture.parent_argument(),
            UPDATED_PATH,
            bound.then_some(source_url),
            || Ok(()),
        );

        assert!(matches!(result, Err(Error::Validation { .. })), "{result:?}");
        assert_eq!(git_directory_bytes(&external_gitdir), before);
    }
}

#[test]
fn submodule_source_preflight_returns_owned_checkout_remote_url() {
    let fixture = Fixture::new();
    init_child(fixture.root(), ORIGIN_PATH, CHILD_BODY);
    let source = fixture.root().join(ORIGIN_PATH).canonicalize().unwrap();
    let source_url = source.to_str().unwrap();
    setup_bound_submodule(&fixture, source_url);

    let result = git_engine::submodule_update_source(&fixture.parent_argument(), UPDATED_PATH);

    assert_eq!(result.unwrap().as_deref(), Some(source_url));
}

#[test]
fn submodule_source_preflight_refuses_external_gitfile_before_reading_remote() {
    let fixture = Fixture::new();
    init_child(fixture.root(), ORIGIN_PATH, CHILD_BODY);
    init_child(fixture.root(), ALTERNATE_ORIGIN_PATH, CHILD_BODY_LONGER);
    let source = fixture.root().join(ORIGIN_PATH).canonicalize().unwrap();
    let source_url = source.to_str().unwrap();
    setup_bound_submodule(&fixture, source_url);
    let external = fixture.root().join(ALTERNATE_ORIGIN_PATH);
    let external_repo = Repository::open(&external).unwrap();
    external_repo.remote(DEFAULT_REMOTE_NAME, external.to_str().unwrap()).unwrap();
    let child_gitdir = fixture.parent_path().join(UPDATED_PATH).join(GIT_MARKER);
    std::fs::remove_dir_all(&child_gitdir).unwrap();
    std::fs::write(
        &child_gitdir,
        format!("{GITDIR_PREFIX}{}\n", external.join(GIT_MARKER).display()),
    )
    .unwrap();

    let result = git_engine::submodule_update_source(&fixture.parent_argument(), UPDATED_PATH);

    assert!(
        matches!(result, Err(Error::Validation { reason }) if reason == SUBMODULE_GITDIR_UNOWNED_REASON)
    );
}

#[test]
fn bound_submodule_download_checks_cancellation_during_transfer() {
    let fixture = Fixture::new();
    init_child(fixture.root(), ORIGIN_PATH, CHILD_BODY);
    let source = fixture.root().join(ORIGIN_PATH).canonicalize().unwrap();
    let source_url = source.to_str().unwrap();
    let original = setup_bound_submodule(&fixture, source_url);
    let recorded = advance_recorded_submodule_commit(&fixture, &source);
    let calls = Cell::new(0);

    let result = git_engine::update_submodule_to_recorded_commit(
        &fixture.parent_argument(),
        UPDATED_PATH,
        Some(source_url),
        || {
            let next = calls.get() + 1;
            calls.set(next);
            if next >= FETCH_CALLBACK_CHECKPOINT_CALL { Err(cancelled_job()) } else { Ok(()) }
        },
    );

    assert!(matches!(result, Err(Error::JobCancelled { .. })), "{result:?}");
    assert!(calls.get() >= FETCH_CALLBACK_CHECKPOINT_CALL);
    let child = Repository::open(fixture.parent_path().join(UPDATED_PATH)).unwrap();
    assert_eq!(child.head().unwrap().target(), Some(original));
    assert!(child.find_commit(recorded).is_err());
}

#[test]
fn bound_submodule_clone_checks_cancellation_during_transfer() {
    let fixture = Fixture::new();
    init_child(fixture.root(), ORIGIN_PATH, CHILD_BODY);
    let source = fixture.root().join(ORIGIN_PATH).canonicalize().unwrap();
    let source_url = source.to_str().unwrap();
    setup_bound_submodule(&fixture, source_url);
    std::fs::remove_dir_all(fixture.parent_path().join(UPDATED_PATH)).unwrap();
    let original_head = fixture.parent.head().unwrap().target();
    let calls = Cell::new(0);

    let result = git_engine::update_submodule_to_recorded_commit(
        &fixture.parent_argument(),
        UPDATED_PATH,
        Some(source_url),
        || {
            let next = calls.get() + 1;
            calls.set(next);
            if next >= CLONE_CALLBACK_CHECKPOINT_CALL { Err(cancelled_job()) } else { Ok(()) }
        },
    );

    assert!(matches!(result, Err(Error::JobCancelled { .. })), "{result:?}");
    assert!(calls.get() >= CLONE_CALLBACK_CHECKPOINT_CALL);
    assert_eq!(fixture.parent.head().unwrap().target(), original_head);
    assert!(!fixture.parent_path().join(UPDATED_PATH).join(CHILD_FILE).exists());
}

#[test]
fn bound_submodule_clone_respects_time_budget_during_transfer() {
    let fixture = Fixture::new();
    init_child(fixture.root(), ORIGIN_PATH, CHILD_BODY);
    let source = fixture.root().join(ORIGIN_PATH).canonicalize().unwrap();
    let source_url = source.to_str().unwrap();
    setup_bound_submodule(&fixture, source_url);
    std::fs::remove_dir_all(fixture.parent_path().join(UPDATED_PATH)).unwrap();
    let calls = Cell::new(0);

    let result = git_engine::update_submodule_to_recorded_commit(
        &fixture.parent_argument(),
        UPDATED_PATH,
        Some(source_url),
        || {
            let next = calls.get() + 1;
            calls.set(next);
            if next == CLONE_CALLBACK_CHECKPOINT_CALL {
                std::thread::sleep(FETCH_TIMEOUT_CALLBACK_DELAY);
            }
            Ok(())
        },
    );

    assert!(
        matches!(result, Err(Error::Validation { reason }) if reason == SUBMODULE_FETCH_TIMEOUT_REASON)
    );
    assert!(calls.get() >= CLONE_CALLBACK_CHECKPOINT_CALL);
    assert!(!fixture.parent_path().join(UPDATED_PATH).join(CHILD_FILE).exists());
}

#[test]
fn bound_submodule_download_respects_time_budget_during_transfer() {
    let fixture = Fixture::new();
    init_child(fixture.root(), ORIGIN_PATH, CHILD_BODY);
    let source = fixture.root().join(ORIGIN_PATH).canonicalize().unwrap();
    let source_url = source.to_str().unwrap();
    setup_bound_submodule(&fixture, source_url);
    advance_recorded_submodule_commit(&fixture, &source);
    let calls = Cell::new(0);

    let result = git_engine::update_submodule_to_recorded_commit(
        &fixture.parent_argument(),
        UPDATED_PATH,
        Some(source_url),
        || {
            let next = calls.get() + 1;
            calls.set(next);
            if next == FETCH_CALLBACK_CHECKPOINT_CALL {
                std::thread::sleep(FETCH_TIMEOUT_CALLBACK_DELAY);
            }
            Ok(())
        },
    );

    assert!(
        matches!(result, Err(Error::Validation { reason }) if reason == SUBMODULE_FETCH_TIMEOUT_REASON)
    );
    assert!(calls.get() >= FETCH_CALLBACK_CHECKPOINT_CALL);
}

#[test]
fn bound_submodule_update_refuses_superproject_rewrite_before_clone() {
    let fixture = Fixture::new();
    init_child(fixture.root(), ORIGIN_PATH, CHILD_BODY);
    let alternate = init_child(fixture.root(), ALTERNATE_ORIGIN_PATH, CHILD_BODY_LONGER);
    let source = fixture.root().join(ORIGIN_PATH).canonicalize().unwrap();
    let other = fixture.root().join(ALTERNATE_ORIGIN_PATH).canonicalize().unwrap();
    let source_url = source.to_str().unwrap();
    setup_bound_submodule(&fixture, source_url);
    std::fs::remove_dir_all(fixture.parent_path().join(UPDATED_PATH)).unwrap();
    configure_source_rewrite(&fixture.parent, source_url, other.to_str().unwrap());

    let result = git_engine::update_submodule_to_recorded_commit(
        &fixture.parent_argument(),
        UPDATED_PATH,
        Some(source_url),
        || Ok(()),
    );

    assert!(
        matches!(result, Err(Error::Validation { reason }) if reason == SOURCE_REWRITTEN_REASON)
    );
    assert!(!fixture.parent_path().join(UPDATED_PATH).exists());
    assert_eq!(Repository::open(&other).unwrap().head().unwrap().target(), Some(alternate));
}

#[test]
fn bound_submodule_update_refuses_superproject_rewrite_before_fetch() {
    let fixture = Fixture::new();
    init_child(fixture.root(), ORIGIN_PATH, CHILD_BODY);
    init_child(fixture.root(), ALTERNATE_ORIGIN_PATH, CHILD_BODY_LONGER);
    let source = fixture.root().join(ORIGIN_PATH).canonicalize().unwrap();
    let other = fixture.root().join(ALTERNATE_ORIGIN_PATH).canonicalize().unwrap();
    let source_url = source.to_str().unwrap();
    let original = setup_bound_submodule(&fixture, source_url);
    let recorded = advance_recorded_submodule_commit(&fixture, &source);
    configure_source_rewrite(&fixture.parent, source_url, other.to_str().unwrap());

    let result = git_engine::update_submodule_to_recorded_commit(
        &fixture.parent_argument(),
        UPDATED_PATH,
        Some(source_url),
        || Ok(()),
    );

    assert!(
        matches!(result, Err(Error::Validation { reason }) if reason == SOURCE_REWRITTEN_REASON)
    );
    let child = Repository::open(fixture.parent_path().join(UPDATED_PATH)).unwrap();
    assert_eq!(child.head().unwrap().target(), Some(original));
    assert!(child.find_commit(recorded).is_err());
}

#[test]
fn bound_submodule_update_refuses_child_rewrite_before_fetch() {
    let fixture = Fixture::new();
    init_child(fixture.root(), ORIGIN_PATH, CHILD_BODY);
    init_child(fixture.root(), ALTERNATE_ORIGIN_PATH, CHILD_BODY_LONGER);
    let source = fixture.root().join(ORIGIN_PATH).canonicalize().unwrap();
    let other = fixture.root().join(ALTERNATE_ORIGIN_PATH).canonicalize().unwrap();
    let source_url = source.to_str().unwrap();
    let original = setup_bound_submodule(&fixture, source_url);
    let recorded = advance_recorded_submodule_commit(&fixture, &source);
    let child = Repository::open(fixture.parent_path().join(UPDATED_PATH)).unwrap();
    configure_source_rewrite(&child, source_url, other.to_str().unwrap());

    let result = git_engine::update_submodule_to_recorded_commit(
        &fixture.parent_argument(),
        UPDATED_PATH,
        Some(source_url),
        || Ok(()),
    );

    assert!(
        matches!(result, Err(Error::Validation { reason }) if reason == SOURCE_REWRITTEN_REASON)
    );
    assert_eq!(child.head().unwrap().target(), Some(original));
    assert!(child.find_commit(recorded).is_err());
}

#[test]
fn remove_submodule_rejects_path_not_declared_in_gitmodules() {
    let fixture = Fixture::new();
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();

    let result = git_engine::remove_submodule(&fixture.parent_argument(), BETA_PATH);
    assert!(matches!(result, Err(Error::Validation { .. })), "got {result:?}");
}

#[test]
fn remove_submodule_refuses_when_child_worktree_is_dirty() {
    let fixture = Fixture::new();
    let child_root = fixture.parent_path().join(ALPHA_PATH);
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();

    std::fs::write(child_root.join(CHILD_FILE), CHILD_BODY_LONGER).unwrap();

    let result = git_engine::remove_submodule(&fixture.parent_argument(), ALPHA_PATH);
    assert!(matches!(result, Err(Error::Validation { .. })), "got {result:?}");
    assert!(child_root.exists());
}

#[test]
fn remove_submodule_refuses_and_leaves_tree_untouched_when_gitmodules_header_is_unmatched() {
    let fixture = Fixture::new();
    let child_root = fixture.parent_path().join(ALPHA_PATH);
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    // see NGG-193: header lacks whitespace before the quoted name, so it is
    // resolvable but `gitmodules_header_matches` cannot re-find it (B4).
    let unmatchable_gitmodules =
        format!("[submodule\"{ALPHA_NAME}\"]\n\tpath = {ALPHA_PATH}\n\turl = \"{HTTPS_URL}\"\n");
    std::fs::write(fixture.parent_path().join(GITMODULES_FILE), unmatchable_gitmodules).unwrap();
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();

    let result = git_engine::remove_submodule(&fixture.parent_argument(), ALPHA_PATH);

    assert!(
        matches!(
            result,
            Err(Error::SubmoduleRemovalRefused {
                reason: SubmoduleRemovalRefusal::GitmodulesSectionMissing,
                ..
            })
        ),
        "expected GitmodulesSectionMissing, got {result:?}"
    );
    assert!(child_root.exists(), "a refused removal must not delete the child worktree");
    assert!(child_root.join(CHILD_FILE).exists());
    let gitmodules_text =
        std::fs::read_to_string(fixture.parent_path().join(GITMODULES_FILE)).unwrap();
    assert!(gitmodules_text.contains(ALPHA_NAME), "a refused removal must not rewrite .gitmodules");
    let mut index = fixture.parent.index().unwrap();
    index.read(true).unwrap();
    assert!(
        index.get_path(Path::new(ALPHA_PATH), 0).is_some(),
        "a refused removal must not remove the gitlink from the index"
    );
}

#[test]
fn remove_submodule_deletes_worktree_config_entry_and_index_entry() {
    let fixture = Fixture::new();
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();
    fixture
        .parent
        .config()
        .unwrap()
        .set_str(&format!("submodule.{ALPHA_NAME}.url"), HTTPS_URL)
        .unwrap();

    git_engine::remove_submodule(&fixture.parent_argument(), ALPHA_PATH).unwrap();

    assert!(!fixture.parent_path().join(ALPHA_PATH).exists());
    let gitmodules_text =
        std::fs::read_to_string(fixture.parent_path().join(GITMODULES_FILE)).unwrap();
    assert!(!gitmodules_text.contains(ALPHA_NAME));
    let mut index = fixture.parent.index().unwrap();
    index.read(true).unwrap();
    assert!(index.get_path(Path::new(ALPHA_PATH), 0).is_none());
    assert_url_key_absent(&fixture, ALPHA_NAME);
}

#[cfg(unix)]
#[test]
fn remove_submodule_publishes_gitmodules_with_rename() {
    use std::os::unix::fs::MetadataExt;

    let fixture = Fixture::new();
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();
    let path = fixture.parent_path().join(GITMODULES_FILE);
    let before = std::fs::metadata(&path).unwrap().ino();

    git_engine::remove_submodule(&fixture.parent_argument(), ALPHA_PATH).unwrap();

    assert_ne!(std::fs::metadata(&path).unwrap().ino(), before);
    assert!(!std::fs::read_to_string(path).unwrap().contains(ALPHA_NAME));
}

#[cfg(not(unix))]
#[test]
fn remove_submodule_refuses_writable_gitmodules_on_non_unix() {
    let fixture = Fixture::new();
    let child_root = fixture.parent_path().join(ALPHA_PATH);
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();

    let result = git_engine::remove_submodule(&fixture.parent_argument(), ALPHA_PATH);
    assert!(matches!(result, Err(Error::Validation { .. })), "got {result:?}");
    assert!(child_root.join(CHILD_FILE).exists());
}

#[test]
fn remove_submodule_refuses_a_foreign_directory_holding_files() {
    let fixture = Fixture::new();
    write_file(&fixture.parent_path().join(BETA_PATH), CHILD_FILE, CHILD_BODY);
    fixture.declare(&[declaration(BETA_NAME, BETA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(BETA_PATH, synthetic_oid(230));
    fixture.commit_parent();

    let result = git_engine::remove_submodule(&fixture.parent_argument(), BETA_PATH);
    assert!(matches!(result, Err(Error::Validation { .. })), "got {result:?}");
    assert!(fixture.parent_path().join(BETA_PATH).join(CHILD_FILE).exists());
}

#[test]
fn remove_submodule_rejects_absolute_section_name() {
    let fixture = Fixture::new();
    write_file(&fixture.outside_path(), SENTINEL_FILE, SENTINEL_BODY);
    let sentinel = fixture.outside_path().join(SENTINEL_FILE);
    let hostile_name = fixture.outside_path().to_string_lossy().to_string();
    fixture.declare(&[declaration(&hostile_name, HOSTILE_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(HOSTILE_PATH, synthetic_oid(220));
    fixture.commit_parent();

    let result = git_engine::remove_submodule(&fixture.parent_argument(), HOSTILE_PATH);
    assert!(matches!(result, Err(Error::Validation { .. })), "got {result:?}");
    assert!(sentinel.exists());
}

#[test]
fn remove_submodule_rejects_parent_traversal_section_name() {
    let fixture = Fixture::new();
    write_file(&fixture.outside_path(), SENTINEL_FILE, SENTINEL_BODY);
    let sentinel = fixture.outside_path().join(SENTINEL_FILE);
    fixture.declare(&[declaration(NAME_ESCAPING_PARENT, HOSTILE_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(HOSTILE_PATH, synthetic_oid(221));
    fixture.commit_parent();

    let result = git_engine::remove_submodule(&fixture.parent_argument(), HOSTILE_PATH);
    assert!(matches!(result, Err(Error::Validation { .. })), "got {result:?}");
    assert!(sentinel.exists());
}

#[cfg(unix)]
#[test]
fn remove_submodule_refuses_when_worktree_path_escapes_through_symlink() {
    let fixture = Fixture::new();
    let real_parent = fixture.parent_path().join(REAL_DIRECTORY);
    std::fs::create_dir_all(&real_parent).unwrap();
    let real = init_child(&real_parent, DEEP_NAME, CHILD_BODY);
    std::os::unix::fs::symlink(&real_parent, fixture.parent_path().join(LINK_DIRECTORY)).unwrap();

    let linked_path = format!("{LINK_DIRECTORY}/{DEEP_NAME}");
    fixture.declare(&[declaration(DEEP_NAME, &linked_path, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(&linked_path, real);
    fixture.commit_parent();

    let result = git_engine::remove_submodule(&fixture.parent_argument(), &linked_path);
    assert!(matches!(result, Err(Error::Validation { .. })), "got {result:?}");
    assert!(real_parent.join(DEEP_NAME).join(GIT_MARKER).exists());
}

#[test]
fn remove_submodule_deletes_relocated_modules_directory() {
    let fixture = Fixture::new();
    let child_root = fixture.parent_path().join(DELTA_PATH);
    let delta = init_child(&fixture.parent_path(), DELTA_PATH, CHILD_BODY);

    let modules = fixture.parent_path().join(MODULES_DIRECTORY);
    std::fs::create_dir_all(&modules).unwrap();
    let relocated = modules.join(DELTA_NAME);
    std::fs::rename(child_root.join(GIT_MARKER), &relocated).unwrap();
    let mut config = git2::Config::open(&relocated.join(CONFIG_FILE)).unwrap();
    config.set_str(WORKTREE_KEY, &format!("{DELTA_WORKTREE_PREFIX}{DELTA_PATH}")).unwrap();
    std::fs::write(
        child_root.join(GIT_MARKER),
        format!("{GITDIR_PREFIX}{DELTA_GITDIR_PREFIX}{MODULES_DIRECTORY}/{DELTA_NAME}\n"),
    )
    .unwrap();

    fixture.declare(&[declaration(DELTA_NAME, DELTA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(DELTA_PATH, delta);
    fixture.commit_parent();

    git_engine::remove_submodule(&fixture.parent_argument(), DELTA_PATH).unwrap();

    assert!(!child_root.exists());
    assert!(!relocated.exists());
    let gitmodules_text =
        std::fs::read_to_string(fixture.parent_path().join(GITMODULES_FILE)).unwrap();
    assert!(!gitmodules_text.contains(DELTA_NAME));
    let mut index = fixture.parent.index().unwrap();
    index.read(true).unwrap();
    assert!(index.get_path(Path::new(DELTA_PATH), 0).is_none());
}

fn assert_url_key_absent(fixture: &Fixture, name: &str) {
    let key = format!("submodule.{name}.url");
    assert!(fixture.parent.config().unwrap().get_string(&key).is_err());
}

#[test]
fn init_submodule_refuses_rejected_configured_url() {
    let fixture = Fixture::new();
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, REJECTED_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, synthetic_oid(200));
    fixture.commit_parent();

    let result = git_engine::init_submodule(&fixture.parent_argument(), ALPHA_PATH);
    assert!(
        matches!(
            result,
            Err(Error::SubmoduleUrlUnusable { reason: SubmoduleUrlRefusal::UnsupportedForm, .. })
        ),
        "got {result:?}"
    );
    assert_url_key_absent(&fixture, ALPHA_NAME);
}

#[test]
fn sync_submodule_url_refuses_rejected_configured_url() {
    let fixture = Fixture::new();
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, REJECTED_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, synthetic_oid(201));
    fixture.commit_parent();

    let result = git_engine::sync_submodule_url(&fixture.parent_argument(), ALPHA_PATH);
    assert!(
        matches!(
            result,
            Err(Error::SubmoduleUrlUnusable { reason: SubmoduleUrlRefusal::UnsupportedForm, .. })
        ),
        "got {result:?}"
    );
    assert_url_key_absent(&fixture, ALPHA_NAME);
}

#[test]
fn update_submodule_to_recorded_commit_refuses_rejected_configured_url() {
    let fixture = Fixture::new();
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, REJECTED_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, synthetic_oid(202));
    fixture.commit_parent();

    let result = git_engine::update_submodule_to_recorded_commit(
        &fixture.parent_argument(),
        ALPHA_PATH,
        None,
        || Ok(()),
    );
    assert!(
        matches!(
            result,
            Err(Error::SubmoduleUrlUnusable { reason: SubmoduleUrlRefusal::UnsupportedForm, .. })
        ),
        "got {result:?}"
    );
    assert_url_key_absent(&fixture, ALPHA_NAME);
}

#[test]
fn remove_submodule_succeeds_despite_rejected_configured_url() {
    let fixture = Fixture::new();
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, REJECTED_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, synthetic_oid(203));
    fixture.commit_parent();

    git_engine::remove_submodule(&fixture.parent_argument(), ALPHA_PATH).unwrap();

    assert_url_key_absent(&fixture, ALPHA_NAME);
    let gitmodules_text =
        std::fs::read_to_string(fixture.parent_path().join(GITMODULES_FILE)).unwrap();
    assert!(!gitmodules_text.contains(ALPHA_NAME));
}

#[test]
fn remove_submodule_fails_on_non_utf8_config_key() {
    let fixture = Fixture::new();
    let child_root = fixture.parent_path().join(ALPHA_PATH);
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    fixture.declare(&[declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();
    fixture
        .parent
        .config()
        .unwrap()
        .set_str(&format!("submodule.{ALPHA_NAME}.url"), HTTPS_URL)
        .unwrap();

    let git_config_path = fixture.parent_path().join(GIT_MARKER).join(CONFIG_FILE);
    let mut raw = std::fs::read(&git_config_path).unwrap();
    raw.extend_from_slice(NON_UTF8_CONFIG_SECTION);
    std::fs::write(&git_config_path, raw).unwrap();

    let result = git_engine::remove_submodule(&fixture.parent_argument(), ALPHA_PATH);
    assert!(matches!(result, Err(Error::Git { .. })), "got {result:?}");
    assert!(child_root.join(CHILD_FILE).exists());
}

#[test]
fn remove_submodule_config_cleanup_does_not_overmatch_dotted_name() {
    let fixture = Fixture::new();
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    fixture.declare(&[
        declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL),
        declaration(ALPHA_DOTTED_NAME, ALPHA_DOTTED_PATH, HTTPS_URL),
    ]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.stage_gitlink(ALPHA_DOTTED_PATH, synthetic_oid(206));
    fixture.commit_parent();
    fixture
        .parent
        .config()
        .unwrap()
        .set_str(&format!("submodule.{ALPHA_NAME}.url"), HTTPS_URL)
        .unwrap();
    fixture
        .parent
        .config()
        .unwrap()
        .set_str(&format!("submodule.{ALPHA_DOTTED_NAME}.url"), HTTPS_URL)
        .unwrap();

    git_engine::remove_submodule(&fixture.parent_argument(), ALPHA_PATH).unwrap();

    assert_url_key_absent(&fixture, ALPHA_NAME);
    let dotted_url = fixture
        .parent
        .config()
        .unwrap()
        .get_string(&format!("submodule.{ALPHA_DOTTED_NAME}.url"))
        .unwrap();
    assert_eq!(dotted_url, HTTPS_URL);

    let gitmodules_text =
        std::fs::read_to_string(fixture.parent_path().join(GITMODULES_FILE)).unwrap();
    assert!(!gitmodules_text.contains(&format!("[submodule \"{ALPHA_NAME}\"]")));
    assert!(gitmodules_text.contains(&format!("[submodule \"{ALPHA_DOTTED_NAME}\"]")));
}

#[cfg(unix)]
#[test]
fn remove_submodule_refuses_when_worktree_path_escapes_through_symlink_outside_worktree() {
    let fixture = Fixture::new();
    let real_parent = fixture.outside_path().join(REAL_DIRECTORY);
    std::fs::create_dir_all(&real_parent).unwrap();
    let real = init_child(&real_parent, DEEP_NAME, CHILD_BODY);
    std::os::unix::fs::symlink(&real_parent, fixture.parent_path().join(LINK_DIRECTORY)).unwrap();

    let linked_path = format!("{LINK_DIRECTORY}/{DEEP_NAME}");
    fixture.declare(&[declaration(DEEP_NAME, &linked_path, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(&linked_path, real);
    fixture.commit_parent();

    let result = git_engine::remove_submodule(&fixture.parent_argument(), &linked_path);
    assert!(matches!(result, Err(Error::Validation { .. })), "got {result:?}");
    assert!(real_parent.join(DEEP_NAME).join(GIT_MARKER).exists());
}

#[test]
fn remove_submodule_preserves_crlf_and_escapes_quoted_header_name() {
    let fixture = Fixture::new();
    let crlf_child = init_child(&fixture.parent_path(), CRLF_QUOTED_PATH, CHILD_BODY);
    let kept_child = init_child(&fixture.parent_path(), CRLF_KEPT_PATH, CHILD_BODY_LONGER);
    std::fs::write(fixture.parent_path().join(GITMODULES_FILE), RAW_CRLF_GITMODULES).unwrap();
    fixture.stage_gitmodules();
    fixture.stage_gitlink(CRLF_QUOTED_PATH, crlf_child);
    fixture.stage_gitlink(CRLF_KEPT_PATH, kept_child);
    fixture.commit_parent();

    git_engine::remove_submodule(&fixture.parent_argument(), CRLF_QUOTED_PATH).unwrap();

    let raw = std::fs::read(fixture.parent_path().join(GITMODULES_FILE)).unwrap();
    let text = String::from_utf8(raw.clone()).unwrap();
    assert!(!text.contains(CRLF_QUOTED_NAME));
    assert!(text.contains(&format!("[submodule \"{CRLF_KEPT_NAME}\"]\r\n")));
    assert!(text.contains(&format!("path = {CRLF_KEPT_PATH}\r\n")));
    assert!(text.ends_with(&format!("url = {CRLF_KEPT_URL}")));
    assert!(!raw.ends_with(b"\n"));
}

#[test]
fn nested_slash_name_is_listed_with_matching_metadata() {
    let fixture = Fixture::new();
    let nested = init_child(&fixture.parent_path(), NESTED_CHILD_PATH, CHILD_BODY);
    fixture.declare(&[declaration(NESTED_CHILD_NAME, NESTED_CHILD_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(NESTED_CHILD_PATH, nested);
    fixture.commit_parent();

    let listing = fixture.list();
    assert!(listing.entries.len() >= MINIMUM_LISTED_ENTRIES);
    let entry = entry_at(&listing, NESTED_CHILD_PATH);
    let SubmoduleMetadata::Configured { name, .. } = &entry.metadata else {
        panic!("expected declared metadata");
    };
    assert_eq!(name, NESTED_CHILD_NAME);
}

#[test]
fn remove_submodule_deletes_nested_modules_directory_leaves_sibling_intact() {
    let fixture = Fixture::new();
    let child_root = fixture.parent_path().join(NESTED_CHILD_PATH);
    let nested = init_child(&fixture.parent_path(), NESTED_CHILD_PATH, CHILD_BODY);

    let modules = fixture.parent_path().join(MODULES_DIRECTORY);
    let relocated = modules.join(NESTED_CHILD_NAME);
    std::fs::create_dir_all(relocated.parent().unwrap()).unwrap();
    std::fs::rename(child_root.join(GIT_MARKER), &relocated).unwrap();
    let mut config = git2::Config::open(&relocated.join(CONFIG_FILE)).unwrap();
    config.set_str(WORKTREE_KEY, &format!("{NESTED_WORKTREE_PREFIX}{NESTED_CHILD_PATH}")).unwrap();
    std::fs::write(
        child_root.join(GIT_MARKER),
        format!("{GITDIR_PREFIX}{DELTA_GITDIR_PREFIX}{MODULES_DIRECTORY}/{NESTED_CHILD_NAME}\n"),
    )
    .unwrap();

    let sibling = modules.join(NESTED_OTHER_NAME);
    std::fs::create_dir_all(&sibling).unwrap();
    std::fs::write(sibling.join(SENTINEL_FILE), SENTINEL_BODY).unwrap();

    fixture.declare(&[declaration(NESTED_CHILD_NAME, NESTED_CHILD_PATH, HTTPS_URL)]);
    fixture.stage_gitmodules();
    fixture.stage_gitlink(NESTED_CHILD_PATH, nested);
    fixture.commit_parent();

    git_engine::remove_submodule(&fixture.parent_argument(), NESTED_CHILD_PATH).unwrap();

    assert!(!child_root.exists());
    assert!(!relocated.exists());
    assert!(sibling.join(SENTINEL_FILE).exists());
    let gitmodules_text =
        std::fs::read_to_string(fixture.parent_path().join(GITMODULES_FILE)).unwrap();
    assert!(!gitmodules_text.contains(NESTED_CHILD_NAME));
}

#[test]
fn submodule_names_with_dot_components_are_rejected() {
    let fixture = Fixture::new();
    for name in [
        UNSAFE_NAME_PARENT_TRAVERSAL,
        UNSAFE_NAME_EMBEDDED_TRAVERSAL,
        UNSAFE_NAME_ABSOLUTE,
        UNSAFE_NAME_EMPTY_COMPONENT,
    ] {
        fixture.declare(&[declaration(name, HOSTILE_PATH, HTTPS_URL)]);
        fixture.stage_gitmodules();
        let listing = fixture.list();
        assert!(listing.entries.is_empty(), "name {name:?} got {listing:?}");
        assert!(
            listing.issues.iter().any(|issue| issue.reason == SubmoduleIssueReason::NameRejected),
            "name {name:?} missing NameRejected issue: {listing:?}"
        );
    }
}

// see NGG-193: a literal name backslash must round-trip through
// gitmodules' own `\\` escaping before submodule_name_is_safe sees it.
#[test]
fn submodule_name_with_backslash_component_is_rejected() {
    let fixture = Fixture::new();
    std::fs::write(
        fixture.parent_path().join(GITMODULES_FILE),
        format!("[submodule \"{UNSAFE_NAME_BACKSLASH_ESCAPED}\"]\n\tpath = {HOSTILE_PATH}\n\turl = \"{HTTPS_URL}\"\n"),
    )
    .unwrap();

    let listing = fixture.list();
    assert!(listing.entries.is_empty(), "got {listing:?}");
    assert!(
        listing.issues.iter().any(|issue| issue.reason == SubmoduleIssueReason::NameRejected),
        "missing NameRejected issue: {listing:?}"
    );
}

#[test]
fn remove_submodule_removes_a_dotted_section_header() {
    let fixture = Fixture::new();
    let alpha = init_child(&fixture.parent_path(), ALPHA_PATH, CHILD_BODY);
    std::fs::write(
        fixture.parent_path().join(GITMODULES_FILE),
        format!("[submodule.{ALPHA_NAME}]\n\tpath = {ALPHA_PATH}\n\turl = \"{HTTPS_URL}\"\n"),
    )
    .unwrap();
    fixture.stage_gitmodules();
    fixture.stage_gitlink(ALPHA_PATH, alpha);
    fixture.commit_parent();

    git_engine::remove_submodule(&fixture.parent_argument(), ALPHA_PATH).unwrap();

    assert!(!fixture.parent_path().join(ALPHA_PATH).exists());
    let gitmodules_text =
        std::fs::read_to_string(fixture.parent_path().join(GITMODULES_FILE)).unwrap();
    assert!(!gitmodules_text.contains(ALPHA_NAME));
    let mut index = fixture.parent.index().unwrap();
    index.read(true).unwrap();
    assert!(index.get_path(Path::new(ALPHA_PATH), 0).is_none());
}

fn cancelled_job() -> Error {
    Error::JobCancelled {
        query_key: "submodule-test".to_string(),
        sequence: 1,
        reason: "requestedByUser".to_string(),
        cause: shared_errors::JobCancellationCause::RequestedByUser,
    }
}

#[test]
fn checkout_submodule_commit_rejects_invalid_targets_and_preserves_dirty_work() {
    let fixture = Fixture::new();
    let original = init_child(fixture.root(), ORIGIN_PATH, CHILD_BODY);
    let source = fixture.root().join(ORIGIN_PATH);
    setup_bound_submodule(&fixture, source.to_str().unwrap());
    let child_root = fixture.parent_path().join(UPDATED_PATH);
    let child = Repository::open(&child_root).unwrap();
    git_engine::checkout_submodule_commit(
        &fixture.parent_argument(),
        UPDATED_PATH,
        &original.to_string(),
    )
    .unwrap();
    assert_eq!(child.head().unwrap().target(), Some(original));
    write_file(&child_root, CHILD_FILE, CHILD_BODY_LONGER);
    let mut index = child.index().unwrap();
    index.add_path(Path::new(CHILD_FILE)).unwrap();
    index.write().unwrap();
    let target = commit(&child, CHILD_COMMIT);
    let original_commit = child.find_commit(original).unwrap();
    child
        .checkout_tree(
            original_commit.as_object(),
            Some(git2::build::CheckoutBuilder::new().force()),
        )
        .unwrap();
    child.set_head_detached(original).unwrap();
    write_file(&child_root, CHILD_FILE, UNTRACKED_BODY);
    let parent_index = std::fs::read(fixture.parent.path().join(INDEX_FILE)).unwrap();
    assert!(!parent_index.is_empty());
    let target_string = target.to_string();
    let missing = synthetic_oid(0).to_string();
    assert!(child.find_commit(Oid::from_str(&missing).unwrap()).is_err());
    for (path, oid, validation) in [
        (ESCAPING_PATH, target_string.as_str(), true),
        (BETA_PATH, target_string.as_str(), true),
        (UPDATED_PATH, "invalid", true),
        (UPDATED_PATH, missing.as_str(), false),
        (UPDATED_PATH, target_string.as_str(), false),
    ] {
        let error = git_engine::checkout_submodule_commit(&fixture.parent_argument(), path, oid)
            .unwrap_err();
        assert!(matches!(error, Error::Validation { .. } | Error::Git { .. }), "{error}");
        assert_eq!(matches!(error, Error::Validation { .. }), validation, "{path}: {oid}");
        assert_eq!(child.head().unwrap().target(), Some(original));
        assert_eq!(std::fs::read(child_root.join(CHILD_FILE)).unwrap(), UNTRACKED_BODY.as_bytes());
        assert_eq!(std::fs::read(fixture.parent.path().join(INDEX_FILE)).unwrap(), parent_index);
    }
    let external = fixture.outside_path();
    let external_oid = init_child(&external, CONTAINED_PATH, SENTINEL_BODY);
    let external_gitdir = external.join(CONTAINED_PATH).join(GIT_MARKER);
    let child_gitdir = child_root.join(GIT_MARKER);
    std::fs::remove_dir_all(&child_gitdir).unwrap();
    std::fs::write(&child_gitdir, format!("{GITDIR_PREFIX}{}\n", external_gitdir.display()))
        .unwrap();
    let before = git_directory_bytes(&external_gitdir);
    assert!(!before.is_empty());
    let result = git_engine::checkout_submodule_commit(
        &fixture.parent_argument(),
        UPDATED_PATH,
        &external_oid.to_string(),
    );
    assert!(
        matches!(result, Err(Error::Validation { reason }) if reason == SUBMODULE_GITDIR_UNOWNED_REASON)
    );
    assert_eq!(git_directory_bytes(&external_gitdir), before);
}
