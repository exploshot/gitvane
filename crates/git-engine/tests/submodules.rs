use std::cell::Cell;
use std::collections::BTreeMap;
use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use git2::{IndexEntry, IndexTime, Oid, Repository};
use shared_errors::{Error, SubmoduleRemovalRefusal, SubmoduleUrlRefusal, TransportCause};
use shared_types::{
    SubmoduleCheckout, SubmoduleDirty, SubmoduleEntry, SubmoduleIndexPin, SubmoduleInspection,
    SubmoduleIssue, SubmoduleIssueReason, SubmoduleListing, SubmoduleMetadata, SubmodulePin,
    SubmodulePresence, SubmoduleRefusal, SubmoduleUrl, SubmoduleUrlScheme,
};
use test_support::{commit_index, isolate_ambient_git_config, signature, write_file};

use crate::tls_server::{identity, read_headers, tls_acceptor};
use crate::transport_tls::Credentials;

const AUTHOR_NAME: &str = "Test Author";
const OTHER_DIRECTORY_CHILD: &str = "GITVANE_SUBMODULE_OTHER_DIRECTORY_CHILD";
const KEPT_FILE: &str = "keep.txt";
const REFUSAL: &[u8] = b"HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: Basic realm=\"fixture\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
const AUTHOR_EMAIL: &str = "author@example.test";
const PARENT_DIRECTORY: &str = "parent";
const OUTSIDE_DIRECTORY: &str = "outside";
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
const AUTOCRLF_DISABLED: &str = "false";
const WORKTREE_KEY: &str = "core.worktree";
const GITDIR_PREFIX: &str = "gitdir: ";
const MODULES_DIRECTORY: &str = ".git/modules";
const DELTA_GITDIR_PREFIX: &str = "../../";
const ORIGIN_PATH: &str = "origin-repo";
const ALTERNATE_ORIGIN_PATH: &str = "alternate-origin-repo";
const SOURCE_ALIAS_PATH: &str = "source-alias";
const UPDATED_PATH: &str = "updated";
const SOURCE_REWRITTEN_REASON: &str = "submodule source URL was rewritten";
const SUBMODULE_GITDIR_UNOWNED_REASON: &str =
    "submodule Git directory is not owned by this repository";
const FETCH_CALLBACK_CHECKPOINT_CALL: usize = 4;
const INSTEAD_OF_SUFFIX: &str = ".insteadOf";

const GITLINK_MODE: u32 = 0o160_000;
const INDEX_STAGE_SHIFT: u16 = 12;
const STAGE_MERGED: u16 = 0;
const STAGE_BASE: u16 = 1;
const STAGE_OURS: u16 = 2;
const STAGE_THEIRS: u16 = 3;

const MINIMUM_LISTED_ENTRIES: usize = 1;
const MINIMUM_REPORTED_ISSUES: usize = 1;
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
const NESTED_CHILD_NAME: &str = "nested/child";
const NESTED_OTHER_NAME: &str = "nested/other";
const NESTED_CHILD_PATH: &str = "libs/nested-child";
const NESTED_WORKTREE_PREFIX: &str = "../../../../";
const UNSAFE_NAME_PARENT_TRAVERSAL: &str = "../x";
const UNSAFE_NAME_EMBEDDED_TRAVERSAL: &str = "a/../b";
const UNSAFE_NAME_ABSOLUTE: &str = "/abs";
const UNSAFE_NAME_EMPTY_COMPONENT: &str = "a//b";
const DEEP_NAME: &str = "deep";
const CONTAINED_PATH: &str = "contained";
const ESCAPING_NAME: &str = "escape";
const ESCAPING_PATH: &str = "../escape";
const DOTGIT_NAME: &str = "dotgit";
const DOTGIT_PATH: &str = ".git/hooks";
const HOSTILE_PATH: &str = "libs/hostile";
const NAME_ESCAPING_PARENT: &str = "../escape";
const SENTINEL_FILE: &str = "sentinel.txt";
const SENTINEL_BODY: &str = "sentinel\n";

const FOREIGN_STORE: &str = "belongs to another folder";
const HTTPS_URL: &str = "https://carol:s3cr3t@example.test/org/repo.git?token=abc#fragment";
const UNREACHABLE_HTTPS_URL: &str = "https://127.0.0.1:1/repository.git";
const HTTPS_DISPLAY: &str = "https://example.test/org/repo.git";
const SCP_URL: &str = "git@example.test:org/repo.git";
const RELATIVE_URL: &str = "../sibling.git";
const REJECTED_URL: &str = "--upload-pack=/tmp/x";
const SECRET_FRAGMENT: &str = "s3cr3t";
const USERINFO_MARKER: char = '@';
const QUERY_MARKER: char = '?';
const FRAGMENT_MARKER: char = '#';

const ALPHA_DOTTED_NAME: &str = "alpha.child";
const ALPHA_DOTTED_PATH: &str = "libs/alpha-child";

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
        test_support::stage(&parent, README_FILE);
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
        test_support::stage(&self.parent, GITMODULES_FILE);
    }

    fn stage_gitlink(&self, path: &str, oid: Oid) {
        let mut index = self.parent.index().unwrap();
        index.add(&gitlink_entry(path, oid, STAGE_MERGED)).unwrap();
        index.write().unwrap();
    }

    fn declare(&self, declarations: &[Declaration<'_>]) {
        write_gitmodules(&self.parent_path(), declarations);
    }

    fn init_alpha(&self, url: &str) {
        let alpha = init_child(&self.parent_path(), ALPHA_PATH, CHILD_BODY);
        self.commit_declaration(ALPHA_NAME, ALPHA_PATH, url, alpha);
    }

    fn commit_declaration(&self, name: &str, path: &str, url: &str, oid: Oid) {
        self.declare(&[declaration(name, path, url)]);
        self.stage_gitmodules();
        self.stage_gitlink(path, oid);
        self.commit_parent();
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
    commit_index(repository, message, &signature(AUTHOR_NAME, AUTHOR_EMAIL))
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
    test_support::stage(&child, CHILD_FILE);
    commit(&child, CHILD_COMMIT)
}

fn synthetic_oid(seed: usize) -> Oid {
    Oid::from_str(&format!("{:040x}", seed + 1)).unwrap()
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

fn available_dirty(checkout: &SubmoduleCheckout) -> &SubmoduleDirty {
    match checkout {
        SubmoduleCheckout::Available { dirty, .. } => dirty,
        other => panic!("expected an available checkout, got {other:?}"),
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
fn conflicted_gitlink_reports_every_stage() {
    let fixture = Fixture::new();
    let merged = synthetic_oid(10);
    fixture.commit_declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL, merged);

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
fn dirty_child_reports_modified_and_untracked_counts() {
    let fixture = Fixture::new();
    let child_root = fixture.parent_path().join(ALPHA_PATH);
    fixture.init_alpha(HTTPS_URL);

    std::fs::write(child_root.join(CHILD_FILE), CHILD_BODY_LONGER).unwrap();
    std::fs::write(child_root.join(UNTRACKED_FILE), UNTRACKED_BODY).unwrap();

    let inspection = fixture.inspect(ALPHA_PATH);
    assert_eq!(
        available_dirty(&inspection.checkout),
        &SubmoduleDirty::Dirty {
            modified: ONE_FINDING,
            staged: NO_FINDINGS,
            untracked: ONE_FINDING,
            truncated: false,
        }
    );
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

    fixture.commit_declaration(GAMMA_NAME, GAMMA_PATH, HTTPS_URL, synthetic_oid(40));

    let listing = fixture.list();
    assert!(listing.entries.len() >= MINIMUM_LISTED_ENTRIES);
    assert_eq!(entry_at(&listing, GAMMA_PATH).presence, SubmodulePresence::Present);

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

    fixture.commit_declaration(ALPHA_NAME, ALPHA_PATH, HTTPS_URL, real);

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
    assert_eq!(scp.display, SCP_URL);
    assert_eq!(scp.scheme, SubmoduleUrlScheme::ScpLike);
    assert!(!scp.redacted);

    let relative = configured_url(&entry_at(&listing, GAMMA_PATH).metadata).unwrap();
    assert_eq!(relative.display, RELATIVE_URL);
    assert_eq!(relative.scheme, SubmoduleUrlScheme::Relative);
    assert!(!relative.redacted);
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
fn init_submodule_configures_declared_submodule_locally() {
    type ConfigureSubmodule = fn(&str, &str) -> Result<(), Error>;
    let operations: [(&str, ConfigureSubmodule); 2] =
        [("init", git_engine::init_submodule), ("sync", git_engine::sync_submodule_url)];
    for (name, operation) in operations {
        let fixture = Fixture::new();
        fixture.init_alpha(HTTPS_URL);
        operation(&fixture.parent_argument(), ALPHA_PATH).unwrap();
        let key = format!("submodule.{ALPHA_NAME}.url");
        let configured_url = fixture.parent.config().unwrap().get_string(&key).unwrap();
        assert_eq!(configured_url, HTTPS_URL, "{name}");
    }
}

#[test]
fn update_submodule_attempts_anonymous_https_before_requesting_credentials() {
    let fixture = Fixture::new();
    fixture.init_alpha(UNREACHABLE_HTTPS_URL);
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
    assert!(
        matches!(result, Err(Error::Transport { cause: TransportCause::ConnectionRefused, .. })),
        "got {result:?}"
    );
    assert_eq!(credentials.0.load(Ordering::SeqCst), 0);
}

#[test]
fn a_refused_submodule_clone_leaves_the_folder_the_process_stands_in_alone() {
    if std::env::var_os(OTHER_DIRECTORY_CHILD).is_none() {
        let other = tempfile::tempdir().unwrap();
        Repository::init(other.path()).unwrap();
        let kept = other.path().join(ALPHA_PATH).join(KEPT_FILE);
        std::fs::create_dir_all(kept.parent().unwrap()).unwrap();
        std::fs::write(&kept, CHILD_BODY).unwrap();
        let output = test_support::test_process(&test_support::this_test())
            .env(OTHER_DIRECTORY_CHILD, "1")
            .current_dir(other.path())
            .output()
            .unwrap();
        test_support::assert_one_test_ran(&output);
        assert_eq!(std::fs::read_to_string(kept).unwrap(), CHILD_BODY);
        return;
    }
    let fixture = Fixture::new();
    let url = refusing_server(fixture.root());
    fixture.init_alpha(&url);
    let folder = fixture.parent_path().join(ALPHA_PATH);
    std::fs::remove_dir_all(&folder).unwrap();
    git_engine::init_submodule(&fixture.parent_argument(), ALPHA_PATH).unwrap();

    let result = git_engine::update_submodule_with_credentials(
        &fixture.parent_argument(),
        ALPHA_PATH,
        None,
        &Credentials::default(),
        |_| Ok(()),
    );

    assert!(matches!(result, Err(Error::Authentication { .. })), "got {result:?}");
    assert_eq!(std::fs::read_dir(folder).unwrap().count(), 0);
}

fn refusing_server(root: &Path) -> String {
    let (certificate, key) = identity();
    let trusted = root.join("trusted.pem");
    std::fs::write(&trusted, certificate.to_pem().unwrap()).unwrap();
    unsafe { std::env::set_var("GIT_SSL_CAINFO", &trusted) };
    let acceptor = tls_acceptor(&certificate, &key);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = acceptor.accept(stream.unwrap()).unwrap();
            read_headers(&mut stream);
            stream.write_all(REFUSAL).unwrap();
        }
    });
    format!("https://localhost:{port}/repository.git")
}

#[test]
fn update_submodule_to_recorded_commit_checks_out_local_target() {
    let fixture = Fixture::new();
    init_child(fixture.root(), ORIGIN_PATH, CHILD_BODY);
    let origin_argument = fixture.root().join(ORIGIN_PATH).to_string_lossy().to_string();

    setup_bound_submodule(&fixture, &origin_argument);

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
    setup_bound_submodule(&fixture, alias_url);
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
fn remove_submodule_refuses_when_child_worktree_is_dirty() {
    let fixture = Fixture::new();
    let child_root = fixture.parent_path().join(ALPHA_PATH);
    fixture.init_alpha(HTTPS_URL);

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
    // Header lacks whitespace before the quoted name, so it is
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
    fixture.init_alpha(HTTPS_URL);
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

#[test]
fn remove_submodule_refuses_a_foreign_directory_holding_files() {
    let fixture = Fixture::new();
    write_file(&fixture.parent_path().join(BETA_PATH), CHILD_FILE, CHILD_BODY);
    fixture.commit_declaration(BETA_NAME, BETA_PATH, HTTPS_URL, synthetic_oid(230));

    let result = git_engine::remove_submodule(&fixture.parent_argument(), BETA_PATH);
    assert!(matches!(result, Err(Error::Validation { .. })), "got {result:?}");
    assert!(fixture.parent_path().join(BETA_PATH).join(CHILD_FILE).exists());
}

#[test]
fn remove_submodule_rejects_parent_traversal_section_name() {
    let fixture = Fixture::new();
    write_file(&fixture.outside_path(), SENTINEL_FILE, SENTINEL_BODY);
    let sentinel = fixture.outside_path().join(SENTINEL_FILE);
    fixture.commit_declaration(NAME_ESCAPING_PARENT, HOSTILE_PATH, HTTPS_URL, synthetic_oid(221));

    let result = git_engine::remove_submodule(&fixture.parent_argument(), HOSTILE_PATH);
    assert!(matches!(result, Err(Error::Validation { .. })), "got {result:?}");
    assert!(sentinel.exists());
}

fn assert_url_key_absent(fixture: &Fixture, name: &str) {
    let key = format!("submodule.{name}.url");
    assert!(fixture.parent.config().unwrap().get_string(&key).is_err());
}

#[test]
fn update_submodule_to_recorded_commit_refuses_rejected_configured_url() {
    let fixture = Fixture::new();
    fixture.commit_declaration(ALPHA_NAME, ALPHA_PATH, REJECTED_URL, synthetic_oid(202));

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
    fixture.commit_declaration(DEEP_NAME, &linked_path, HTTPS_URL, real);

    let result = git_engine::remove_submodule(&fixture.parent_argument(), &linked_path);
    assert!(matches!(result, Err(Error::Validation { .. })), "got {result:?}");
    assert!(real_parent.join(DEEP_NAME).join(GIT_MARKER).exists());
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

    fixture.commit_declaration(NESTED_CHILD_NAME, NESTED_CHILD_PATH, HTTPS_URL, nested);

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
    test_support::stage(&child, CHILD_FILE);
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

#[test]
fn a_relative_submodule_url_resolves_against_the_parent_remote() {
    let fixture = Fixture::new();
    let root = fixture.root().canonicalize().unwrap();
    let recorded = init_child(&root, "elsewhere/lib.git", CHILD_BODY);
    init_child(&root, "lib.git", CHILD_BODY_LONGER);
    let origin = root.join("elsewhere/app.git");
    fixture.parent.remote("origin", origin.to_str().unwrap()).unwrap();
    write_gitmodules(
        &fixture.parent_path(),
        &[declaration(UPDATED_PATH, UPDATED_PATH, "../lib.git")],
    );
    fixture.stage_gitmodules();
    fixture.stage_gitlink(UPDATED_PATH, recorded);
    fixture.commit_parent();

    git_engine::update_submodule_to_recorded_commit(
        &fixture.parent_argument(),
        UPDATED_PATH,
        None,
        || Ok(()),
    )
    .unwrap();

    let child = Repository::open(fixture.parent_path().join(UPDATED_PATH)).unwrap();
    assert_eq!(child.head().unwrap().target(), Some(recorded));
    let source = root.join("elsewhere/lib.git");
    assert_eq!(child.find_remote("origin").unwrap().url().unwrap(), source.to_str().unwrap());
}

struct Removed {
    fixture: Fixture,
    folder: PathBuf,
    store: PathBuf,
}

impl Removed {
    fn new(store: &str, prepare: impl FnOnce(&Repository)) -> Self {
        let fixture = Fixture::new();
        fixture.init_alpha(UNREACHABLE_HTTPS_URL);
        let folder = fixture.parent_path().join(ALPHA_PATH);
        let child = Repository::open(&folder).unwrap();
        child.remote("origin", UNREACHABLE_HTTPS_URL).unwrap();
        child.config().unwrap().set_str(WORKTREE_KEY, &folder.to_string_lossy()).unwrap();
        prepare(&child);
        drop(child);
        let store = fixture.parent_path().join(MODULES_DIRECTORY).join(store);
        std::fs::create_dir_all(store.parent().unwrap()).unwrap();
        std::fs::rename(folder.join(GIT_MARKER), &store).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        Self { fixture, folder, store }
    }

    fn update(&self) -> Result<(), Error> {
        git_engine::update_submodule_to_recorded_commit(
            &self.fixture.parent_argument(),
            ALPHA_PATH,
            None,
            || Ok(()),
        )
    }

    fn assert_restored(&self) {
        self.update().unwrap();
        let body = std::fs::read_to_string(self.folder.join(CHILD_FILE)).unwrap();
        assert_eq!(body, CHILD_BODY);
        let link = std::fs::read_to_string(self.folder.join(GIT_MARKER)).unwrap();
        let target = link.strip_prefix(GITDIR_PREFIX).unwrap().trim_end();
        assert_eq!(Path::new(target), self.store.canonicalize().unwrap());
    }

    fn assert_refused(&self, expected: &str) {
        let index = std::fs::read(self.store.join(INDEX_FILE)).unwrap();
        let result = self.update();
        assert!(
            matches!(&result, Err(Error::Validation { reason }) if reason.contains(expected)),
            "{result:?}"
        );
        assert!(!self.folder.join(GIT_MARKER).exists());
        assert_eq!(std::fs::read(self.store.join(INDEX_FILE)).unwrap(), index);
    }
}

fn point_worktree(child: &Repository, recorded: &str) {
    child.config().unwrap().set_str(WORKTREE_KEY, recorded).unwrap();
}

#[test]
fn update_recreates_a_removed_submodule_folder_from_its_stored_repository() {
    Removed::new(ALPHA_NAME, |_| ()).assert_restored();
    Removed::new(ALPHA_PATH, |_| ()).assert_restored();
    Removed::new(ALPHA_NAME, |child| point_worktree(child, "../../../libs/moved-away"))
        .assert_restored();
}

#[test]
fn a_stored_repository_of_another_folder_or_with_staged_changes_is_refused() {
    Removed::new(ALPHA_NAME, |child| point_worktree(child, "../../../libs"))
        .assert_refused(FOREIGN_STORE);
    Removed::new(ALPHA_NAME, |child| {
        child.config().unwrap().set_bool("extensions.worktreeConfig", true).unwrap();
        std::fs::write(
            child.path().join("config.worktree"),
            "[core]\n\tworktree = ../../../libs\n",
        )
        .unwrap();
    })
    .assert_refused(FOREIGN_STORE);
    Removed::new(ALPHA_NAME, |child| {
        write_file(child.workdir().unwrap(), UNTRACKED_FILE, UNTRACKED_BODY);
        test_support::stage(child, UNTRACKED_FILE);
    })
    .assert_refused("staged changes");
}

#[test]
fn a_stored_repository_with_another_address_is_used_after_sync() {
    let removed = Removed::new(ALPHA_NAME, |child| {
        child.remote_set_url("origin", HTTPS_DISPLAY).unwrap();
    });
    removed.assert_refused("another address");
    git_engine::sync_submodule_url(&removed.fixture.parent_argument(), ALPHA_PATH).unwrap();
    removed.assert_restored();
}

#[test]
fn the_store_named_like_the_path_is_left_to_the_submodule_of_that_name() {
    let removed = Removed::new(ALPHA_PATH, |_| ());
    let declared = [
        declaration(ALPHA_NAME, ALPHA_PATH, UNREACHABLE_HTTPS_URL),
        declaration(ALPHA_PATH, BETA_PATH, UNREACHABLE_HTTPS_URL),
    ];
    removed.fixture.declare(&declared);
    assert!(removed.update().is_err());
    assert!(!removed.folder.join(GIT_MARKER).exists());
    assert!(removed.store.join(INDEX_FILE).is_file());
}

#[test]
fn a_failed_update_takes_back_only_the_link_it_wrote() {
    let removed = Removed::new(ALPHA_NAME, |_| ());
    let link = removed.folder.join(GIT_MARKER);
    let recorded = Repository::open_bare(&removed.store).unwrap().head().unwrap().target().unwrap();

    removed.fixture.stage_gitlink(ALPHA_PATH, synthetic_oid(1));
    assert!(removed.update().is_err());
    assert!(!link.exists());
    assert!(removed.store.join(CONFIG_FILE).is_file());

    removed.fixture.stage_gitlink(ALPHA_PATH, recorded);
    removed.assert_restored();
    removed.fixture.stage_gitlink(ALPHA_PATH, synthetic_oid(1));
    assert!(removed.update().is_err());
    assert!(link.is_file());
}

#[test]
fn a_submodule_update_from_a_local_remote_keeps_the_history_cut() {
    let fixture = Fixture::new();
    init_child(fixture.root(), ORIGIN_PATH, CHILD_BODY);
    let source = fixture.root().join(ORIGIN_PATH);
    let cut = setup_bound_submodule(&fixture, source.to_str().unwrap());
    let child = Repository::open(fixture.parent_path().join(UPDATED_PATH)).unwrap();
    let shallow = child.commondir().join("shallow");
    std::fs::write(&shallow, format!("{cut}\n")).unwrap();
    let recorded = advance_recorded_submodule_commit(&fixture, &source);

    git_engine::update_submodule_to_recorded_commit(
        &fixture.parent_argument(),
        UPDATED_PATH,
        None,
        || Ok(()),
    )
    .unwrap();

    assert!(child.find_commit(recorded).is_ok());
    assert_eq!(std::fs::read_to_string(shallow).unwrap(), format!("{cut}\n"));
}

#[test]
fn a_submodule_left_at_the_earlier_commit_is_named_and_updatable_only_when_clean() {
    let fixture = Fixture::new();
    fixture.init_alpha(HTTPS_URL);
    let earlier = fixture.list();
    fixture.stage_gitlink(ALPHA_PATH, synthetic_oid(7));
    fixture.commit_parent();

    let moved = fixture.list().repinned(&earlier);
    let [(path, Some(before))] = moved.as_slice() else {
        panic!("one moved submodule with its earlier pin: {moved:?}");
    };
    assert_eq!(path, ALPHA_PATH);
    assert!(fixture.list().repinned(&fixture.list()).is_empty());
    let left = || fixture.inspect(ALPHA_PATH).checkout.left_behind(Some(before));
    assert_eq!(left(), Some(shared_types::LeftBehind::Updatable));
    let alpha = fixture.parent_path().join(ALPHA_PATH);
    write_file(&alpha, CHILD_FILE, "edited\n");
    assert_eq!(left(), Some(shared_types::LeftBehind::LeftAlone));
    let child = Repository::open(&alpha).unwrap();
    test_support::stage(&child, CHILD_FILE);
    commit(&child, "own commit\n");
    assert_eq!(left(), Some(shared_types::LeftBehind::LeftAlone));
}
