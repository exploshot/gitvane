use std::collections::HashMap;
use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, Once};

use git_engine::{
    FailedObjects, GitEnvironmentPolicy, LeftPointer, LfsFile, LfsObject, LfsObjectSource,
    LfsPermission, LfsServer, TransferAgent, checkout_commit, configure_lfs_objects,
    fill_lfs_pointers, fill_stored_lfs_object, get_repository_status, receive_lfs_part,
    retire_lfs_uploads, stage_file, store_lfs_object,
};
use git2::{FileMode, Oid, Repository, Signature};
use sha2::{Digest, Sha256};
use shared_errors::{Error, LfsDownloadRefusal};

const ATTRIBUTES: &[u8] = b"*.bin filter=lfs\n";
const CONTENT: &[u8] = b"the large content\n";
const OTHER_CONTENT: &[u8] = b"another large content\n";
const REMOTE: &str = "https://ada:secret@forge.example.test/team/files.git";
const SERVER: &str = "https://forge.example.test/team/files.git/info/lfs";
const SKIP_CHILD: &str = "GITVANE_TEST_LFS_SKIP";
const NO_GIT_CHILD: &str = "GITVANE_TEST_LFS_NO_GIT";
const FOREIGN: &str = "files.example.test";
const TOO_LARGE: u64 = 1024 * 1024 * 1024 + 1;

#[derive(Default)]
struct Served {
    objects: HashMap<String, Vec<u8>>,
    offline: bool,
    requests: Vec<Vec<String>>,
    addresses: Vec<Option<String>>,
    standalone: Vec<Option<String>>,
    offered: Vec<Vec<String>>,
    locked: bool,
    left: Vec<(PathBuf, String)>,
    questions: Vec<(LfsPermission, LfsFile)>,
}

static SERVED: Mutex<Option<HashMap<PathBuf, Served>>> = Mutex::new(None);
static INSTALL: Once = Once::new();

struct TestSource;

fn with_served<T>(root: &Path, run: impl FnOnce(&mut Served) -> T) -> T {
    let root = root.canonicalize().unwrap();
    let mut served = SERVED.lock().unwrap();
    run(served.get_or_insert_default().entry(root).or_default())
}

impl LfsObjectSource for TestSource {
    fn fetch(
        &self,
        server: &Arc<LfsServer>,
        objects: &[LfsObject],
        _stopped: &AtomicBool,
    ) -> Result<FailedObjects, Error> {
        let repo_path = server.repo_path();
        let root = Path::new(repo_path);
        let is_locked = root.join(".git/index.lock").exists();
        let answers = with_served(root, |served| {
            served.locked |= is_locked;
            served.addresses.push(server.address().map(|address| address.url().to_string()));
            let name = |agent: &TransferAgent| agent.name().to_owned();
            served.standalone.push(server.standalone_agent().map(name));
            served.offered.push(server.agents().iter().map(name).collect());
            served.requests.push(objects.iter().map(|object| object.oid().to_owned()).collect());
            if served.offline {
                return Err(refused(LfsDownloadRefusal::Unreachable));
            }
            Ok(objects
                .iter()
                .map(|object| (object.clone(), served.objects.get(object.oid()).cloned()))
                .collect::<Vec<_>>())
        })?;
        Ok(answers
            .into_iter()
            .filter_map(|(object, bytes)| {
                let outcome = match bytes {
                    Some(bytes) => store_lfs_object(repo_path, &object, &bytes),
                    None => Err(refused(LfsDownloadRefusal::NotOnServer)),
                };
                outcome.err().map(|error| (object, error))
            })
            .collect())
    }

    fn left_as_pointers(&self, repo_path: &Path, files: Vec<LeftPointer>) {
        with_served(repo_path, |served| {
            for LeftPointer { file, reason } in files {
                served.left.push((file.path.clone(), reason.code().to_owned()));
                if let Some(permission) = LfsPermission::asked_by(&reason) {
                    served.questions.push((permission, file));
                }
            }
        });
    }
}

fn refused(reason: LfsDownloadRefusal) -> Error {
    Error::LfsDownload { host: None, reason }
}

fn left(path: &str, code: &str) -> (PathBuf, String) {
    (path.into(), code.to_owned())
}

fn hash(content: &[u8]) -> String {
    format!("{:x}", Sha256::digest(content))
}

fn pointer(oid: &str, size: u64) -> Vec<u8> {
    format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize {size}\n")
        .into_bytes()
}

fn file(path: &str, content: &[u8]) -> LfsFile {
    let object = LfsObject::from_pointer(
        &hash(content),
        content.len() as u64,
        Some(shared_types::LfsPreviewUse::Uasset),
    );
    let blob = Oid::hash_object(git2::ObjectType::Blob, &pointer_to(content)).unwrap();
    LfsFile { path: path.into(), blob_oid: blob.to_string(), object: object.unwrap() }
}

fn pointer_to(content: &[u8]) -> Vec<u8> {
    pointer(&hash(content), content.len() as u64)
}

struct Fixture {
    directory: tempfile::TempDir,
    repository: Repository,
}

impl Fixture {
    fn new() -> Self {
        INSTALL.call_once(|| configure_lfs_objects(Arc::new(TestSource)).unwrap());
        test_support::isolate_ambient_git_config();
        let (directory, repository) = test_support::repository();
        let mut config = repository.config().unwrap();
        config.set_str("filter.lfs.clean", "git-lfs clean -- %f").unwrap();
        config.set_str("filter.lfs.smudge", "git-lfs smudge -- %f").unwrap();
        config.set_str("filter.lfs.process", "git-lfs filter-process").unwrap();
        config.set_bool("filter.lfs.required", true).unwrap();
        repository.remote("origin", REMOTE).unwrap();
        let fixture = Self { directory, repository };
        let base = fixture.commit(&[("readme", b"base\n")]);
        fixture.repository.set_head_detached(base).unwrap();
        fixture.stage_tree(base);
        fs::write(fixture.root().join("readme"), b"base\n").unwrap();
        fixture
    }

    fn stage_tree(&self, commit: Oid) {
        let tree = self.repository.find_commit(commit).unwrap().tree().unwrap();
        let mut index = self.repository.index().unwrap();
        index.read_tree(&tree).unwrap();
        index.write().unwrap();
    }

    fn root(&self) -> &Path {
        self.directory.path()
    }

    fn commit(&self, files: &[(&str, &[u8])]) -> Oid {
        let mut builder = self.repository.treebuilder(None).unwrap();
        for (name, content) in files {
            let blob = self.repository.blob(content).unwrap();
            builder.insert(*name, blob, FileMode::Blob.into()).unwrap();
        }
        let tree = self.repository.find_tree(builder.write().unwrap()).unwrap();
        let signature = Signature::now("LFS fetch", "lfs@example.test").unwrap();
        self.repository.commit(None, &signature, &signature, "files", &tree, &[]).unwrap()
    }

    fn checkout(&self, files: &[(&str, &[u8])]) {
        let commit = self.commit(files).to_string();
        let root = self.root().to_str().unwrap();
        checkout_commit(root, &commit, GitEnvironmentPolicy::ScrubInherited).unwrap();
    }

    fn serve(&self, oid: &str, bytes: &[u8]) {
        with_served(self.root(), |served| served.objects.insert(oid.to_owned(), bytes.to_vec()));
    }

    fn read(&self, name: &str) -> Vec<u8> {
        fs::read(self.root().join(name)).unwrap()
    }

    fn requests(&self) -> Vec<Vec<String>> {
        with_served(self.root(), |served| served.requests.clone())
    }

    fn left(&self) -> Vec<(PathBuf, String)> {
        with_served(self.root(), |served| served.left.clone())
    }

    fn questions(&self) -> Vec<(LfsPermission, LfsFile)> {
        with_served(self.root(), |served| served.questions.clone())
    }

    fn assert_clean(&self) {
        let status = get_repository_status(self.root().to_str().unwrap()).unwrap();
        assert!(status.entries.is_empty(), "{:?}", status.entries);
    }

    fn configure(&self, key: &str, value: &str) {
        self.repository.config().unwrap().set_str(key, value).unwrap();
    }

    fn filter_with(&self, process: Option<&str>, smudge: &str) {
        self.configure("filter.lfs.smudge", smudge);
        match process {
            Some(process) => self.configure("filter.lfs.process", process),
            None => self.repository.config().unwrap().remove("filter.lfs.process").unwrap(),
        }
    }

    fn assert_skips(&self, is_stored: bool, skips: bool, case: &str) {
        let oid = hash(CONTENT);
        let object =
            self.root().join(".git/lfs/objects").join(&oid[..2]).join(&oid[2..4]).join(&oid);
        if is_stored {
            fs::create_dir_all(object.parent().unwrap()).unwrap();
            fs::write(&object, CONTENT).unwrap();
        }
        self.serve(&oid, CONTENT);
        self.checkout(&[(".gitattributes", ATTRIBUTES), ("a.bin", &pointer_to(CONTENT))]);
        let expected = if skips { pointer_to(CONTENT) } else { CONTENT.to_vec() };
        assert_eq!(self.read("a.bin"), expected, "{case}");
        assert_eq!(self.requests().is_empty(), skips || is_stored, "{case}");
        assert_eq!(object.exists(), is_stored || !skips, "{case}");
        assert!(self.left().is_empty(), "{case}");
    }
}

#[test]
fn missing_objects_are_fetched_in_one_request_before_the_checkout() {
    let fixture = Fixture::new();
    fixture.serve(&hash(CONTENT), CONTENT);
    fixture.serve(&hash(OTHER_CONTENT), OTHER_CONTENT);
    fixture.checkout(&[
        (".gitattributes", ATTRIBUTES),
        ("a.bin", &pointer_to(CONTENT)),
        ("b.bin", &pointer_to(OTHER_CONTENT)),
        ("copy.bin", &pointer_to(CONTENT)),
        ("plain.txt", &pointer_to(OTHER_CONTENT)),
    ]);
    assert_eq!(fixture.read("a.bin"), CONTENT);
    assert_eq!(fixture.read("b.bin"), OTHER_CONTENT);
    assert_eq!(fixture.read("copy.bin"), CONTENT);
    assert_eq!(fixture.read("plain.txt"), pointer_to(OTHER_CONTENT));
    let requests = fixture.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].len(), 2);
    with_served(fixture.root(), |served| {
        assert!(!served.locked);
        assert_eq!(served.addresses, [Some(SERVER.to_owned())]);
    });
    assert!(fixture.left().is_empty());
    fixture.assert_clean();
}

#[test]
fn an_unreachable_server_keeps_the_pointers_and_names_the_files() {
    let fixture = Fixture::new();
    with_served(fixture.root(), |served| served.offline = true);
    let (first, second) = (pointer_to(CONTENT), pointer_to(OTHER_CONTENT));
    fixture.checkout(&[(".gitattributes", ATTRIBUTES), ("a.bin", &first), ("b.bin", &second)]);
    assert_eq!(fixture.read("a.bin"), first);
    assert_eq!(fixture.read("b.bin"), second);
    assert_eq!(fixture.requests().len(), 1);
    assert_eq!(
        fixture.left(),
        [left("a.bin", "lfs_download_unreachable"), left("b.bin", "lfs_download_unreachable")]
    );
    fixture.assert_clean();
}

#[test]
fn content_with_another_hash_is_refused() {
    let fixture = Fixture::new();
    let forged = vec![b'x'; CONTENT.len()];
    fixture.serve(&hash(CONTENT), &forged);
    fixture.serve(&hash(OTHER_CONTENT), OTHER_CONTENT);
    fixture.checkout(&[
        (".gitattributes", ATTRIBUTES),
        ("a.bin", &pointer_to(CONTENT)),
        ("b.bin", &pointer_to(OTHER_CONTENT)),
    ]);
    assert_eq!(fixture.read("a.bin"), pointer_to(CONTENT));
    assert_eq!(fixture.read("b.bin"), OTHER_CONTENT);
    assert_eq!(fixture.left(), [left("a.bin", "lfs_download_content_mismatch")]);
    let oid = hash(CONTENT);
    let stored = fixture.repository.path().join("lfs/objects").join(&oid[..2]).join(&oid[2..4]);
    assert!(!stored.join(&oid).exists());
    fixture.assert_clean();
}

#[test]
fn an_object_above_the_limit_is_not_requested() {
    let fixture = Fixture::new();
    let large = pointer(&hash(CONTENT), TOO_LARGE);
    fixture.checkout(&[(".gitattributes", ATTRIBUTES), ("a.bin", &large)]);
    assert_eq!(fixture.read("a.bin"), large);
    assert!(fixture.requests().is_empty());
    assert_eq!(fixture.left(), [left("a.bin", "lfs_download_too_large")]);
}

#[test]
fn excluded_paths_stay_pointers_without_a_report() {
    let fixture = Fixture::new();
    fixture.serve(&hash(CONTENT), CONTENT);
    let excluded = pointer_to(OTHER_CONTENT);
    fixture.checkout(&[
        (".gitattributes", ATTRIBUTES),
        (".lfsconfig", b"[lfs]\n\tfetchexclude = skipped.bin, other/*\n"),
        ("a.bin", &pointer_to(CONTENT)),
        ("skipped.bin", &excluded),
    ]);
    assert_eq!(fixture.read("a.bin"), CONTENT);
    assert_eq!(fixture.read("skipped.bin"), excluded);
    assert_eq!(fixture.requests(), [[hash(CONTENT)]]);
    assert!(fixture.left().is_empty());
    fixture.assert_clean();
}

#[test]
fn the_configured_include_list_wins_over_the_tracked_one() {
    let fixture = Fixture::new();
    fixture.serve(&hash(CONTENT), CONTENT);
    fixture.configure("lfs.fetchinclude", "a.bin");
    fixture.checkout(&[
        (".gitattributes", ATTRIBUTES),
        (".lfsconfig", b"[lfs]\n\tfetchinclude = b.bin\n"),
        ("a.bin", &pointer_to(CONTENT)),
        ("b.bin", &pointer_to(OTHER_CONTENT)),
    ]);
    assert_eq!(fixture.read("a.bin"), CONTENT);
    assert_eq!(fixture.read("b.bin"), pointer_to(OTHER_CONTENT));
    assert!(fixture.left().is_empty());
}

#[test]
fn a_filter_the_user_configured_still_runs() {
    let fixture = Fixture::new();
    let mut config = fixture.repository.config().unwrap();
    config.remove("filter.lfs.process").unwrap();
    config.set_str("filter.lfs.smudge", "sed s/oid/custom/").unwrap();
    config.set_str("filter.lfs.clean", "sed s/custom/oid/").unwrap();
    let written = String::from_utf8(pointer_to(CONTENT)).unwrap().replace("oid", "custom");
    fixture.checkout(&[(".gitattributes", ATTRIBUTES), ("a.bin", &pointer_to(CONTENT))]);
    assert_eq!(fixture.read("a.bin"), written.as_bytes());
    assert!(fixture.requests().is_empty());
    assert!(fixture.left().is_empty());
}

#[test]
fn objects_of_a_local_remote_are_copied_without_a_request() {
    let origin = Fixture::new();
    let root = origin.root().to_str().unwrap();
    test_support::write_file(origin.root(), ".gitattributes", ATTRIBUTES);
    test_support::write_file(origin.root(), "a.bin", CONTENT);
    stage_file(root, ".gitattributes").unwrap();
    stage_file(root, "a.bin").unwrap();
    let fixture = Fixture::new();
    fixture.repository.remote_set_url("origin", root).unwrap();
    fixture.checkout(&[(".gitattributes", ATTRIBUTES), ("a.bin", &pointer_to(CONTENT))]);
    assert_eq!(fixture.read("a.bin"), CONTENT);
    assert!(fixture.requests().is_empty());
}

#[test]
fn a_configured_extension_runs_on_the_way_in_and_out() {
    let fixture = Fixture::new();
    fixture.configure("lfs.extension.upper.clean", "tr [:lower:] [:upper:]");
    fixture.configure("lfs.extension.upper.smudge", "tr [:upper:] [:lower:]");
    fixture.configure("lfs.extension.upper.priority", "0");
    let root = fixture.root().to_str().unwrap();
    test_support::write_file(fixture.root(), ".gitattributes", ATTRIBUTES);
    test_support::write_file(fixture.root(), "a.bin", CONTENT);
    stage_file(root, ".gitattributes").unwrap();
    stage_file(root, "a.bin").unwrap();
    let mut index = fixture.repository.index().unwrap();
    index.read(true).unwrap();
    let staged = index.get_path(Path::new("a.bin"), 0).unwrap().id;
    let staged = fixture.repository.find_blob(staged).unwrap().content().to_vec();
    let expected = format!(
        "version https://git-lfs.github.com/spec/v1\next-0-upper sha256:{}\noid sha256:{}\nsize {}\n",
        hash(CONTENT),
        hash(&CONTENT.to_ascii_uppercase()),
        CONTENT.len()
    );
    assert_eq!(String::from_utf8(staged.clone()).unwrap(), expected);

    let other = Fixture::new();
    other.serve(&hash(&CONTENT.to_ascii_uppercase()), &CONTENT.to_ascii_uppercase());
    other.configure("lfs.extension.upper.clean", "tr [:lower:] [:upper:]");
    other.configure("lfs.extension.upper.smudge", "tr [:upper:] [:lower:]");
    other.checkout(&[(".gitattributes", ATTRIBUTES), ("a.bin", &staged)]);
    assert_eq!(other.read("a.bin"), CONTENT);
    assert!(other.left().is_empty());
    other.assert_clean();
}

#[test]
fn an_extension_from_the_tracked_configuration_never_runs() {
    let fixture = Fixture::new();
    let stored = CONTENT.to_ascii_uppercase();
    fixture.serve(&hash(&stored), &stored);
    let pointer = format!(
        "version https://git-lfs.github.com/spec/v1\next-0-upper sha256:{}\noid sha256:{}\nsize {}\n",
        hash(CONTENT),
        hash(&stored),
        stored.len()
    );
    let tracked = b"[lfs \"extension.upper\"]\n\tclean = touch ran\n\tsmudge = touch ran\n";
    fixture.checkout(&[
        (".gitattributes", ATTRIBUTES),
        (".lfsconfig", tracked),
        ("a.bin", pointer.as_bytes()),
    ]);
    assert_eq!(fixture.read("a.bin"), pointer.as_bytes());
    assert!(!fixture.root().join("ran").exists());
    let named = fixture.left();
    assert_eq!(named.len(), 1);
    assert_eq!(named[0].0, Path::new("a.bin"));
    fixture.assert_clean();
}

fn asked_server(fixture: &Fixture, tracked: &[u8]) -> Option<String> {
    fixture.serve(&hash(CONTENT), CONTENT);
    fixture.checkout(&[
        (".gitattributes", ATTRIBUTES),
        (".lfsconfig", tracked),
        ("a.bin", &pointer_to(CONTENT)),
    ]);
    with_served(fixture.root(), |served| served.addresses.pop().flatten())
}

#[test]
fn the_tracked_configuration_names_only_a_web_server_without_a_sign_in() {
    let asked_urls = [
        ("https://mallory:token@files.example.test/lfs", FOREIGN),
        ("https://files.example.test:8443/lfs", "files.example.test:8443"),
        ("https://forge.example.test/victim/private.git/info/lfs", "forge.example.test"),
    ];
    for (url, origin) in asked_urls {
        let fixture = Fixture::new();
        let tracked = format!("[lfs]\n\turl = {url}\n");
        assert_eq!(asked_server(&fixture, tracked.as_bytes()), None, "{url}");
        assert!(fixture.requests().is_empty(), "{url}");
        assert_eq!(fixture.left(), [left("a.bin", "lfs_download_repository_names_other_server")]);
        let permission = LfsPermission::Server(origin.to_owned());
        assert_eq!(fixture.questions(), [(permission, file("a.bin", CONTENT))], "{url}");
        fixture.assert_clean();
    }
    let fixture = Fixture::new();
    let named = format!("[lfs]\n\turl = {SERVER}\n");
    assert_eq!(asked_server(&fixture, named.as_bytes()).as_deref(), Some(SERVER));

    let refused_urls = [
        "http://files.example.test/lfs",
        "http://forge.example.test/team/files.git/info/lfs",
        "ssh://git@files.example.test/lfs",
        "git@files.example.test:lfs",
        "file:///srv/lfs",
        "ftp://files.example.test/lfs",
    ];
    for url in refused_urls {
        let fixture = Fixture::new();
        let tracked = format!("[lfs]\n\turl = {url}\n");
        assert_eq!(asked_server(&fixture, tracked.as_bytes()), None, "{url}");
        assert!(fixture.requests().is_empty(), "{url}");
        assert_eq!(fixture.read("a.bin"), pointer_to(CONTENT), "{url}");
        assert_eq!(fixture.left().len(), 1, "{url}");
        assert!(fixture.questions().is_empty(), "{url}");
    }
}

fn fill(fixture: &Fixture, wanted: Option<&[LfsFile]>, permission: Option<LfsPermission>) -> usize {
    let root = fixture.root().to_str().unwrap();
    fill_lfs_pointers(root, GitEnvironmentPolicy::ScrubInherited, wanted, permission).unwrap()
}

#[test]
fn a_permission_fills_exactly_the_named_files_that_are_still_pointers() {
    let fixture = Fixture::new();
    let tracked = b"[lfs]\n\turl = https://files.example.test/lfs\n";
    let (first, other) = (pointer_to(CONTENT), pointer_to(OTHER_CONTENT));
    fixture.serve(&hash(CONTENT), CONTENT);
    fixture.serve(&hash(OTHER_CONTENT), OTHER_CONTENT);
    fixture.checkout(&[
        (".gitattributes", ATTRIBUTES),
        (".lfsconfig", tracked),
        ("a.bin", &first),
        ("changed.bin", &first),
        ("moved.bin", &first),
        ("unnamed.bin", &other),
    ]);
    assert_eq!(fixture.questions().len(), 4);
    fs::write(fixture.root().join("changed.bin"), b"my work\n").unwrap();
    let named = [
        file("a.bin", CONTENT),
        file("changed.bin", CONTENT),
        file("moved.bin", OTHER_CONTENT),
        file("absent.bin", CONTENT),
    ];
    let server = |origin: &str| Some(LfsPermission::Server(origin.to_owned()));
    let refused = [
        None,
        server("other.example.test"),
        server("files.example.test:8443"),
        Some(LfsPermission::Storage(FOREIGN.to_owned())),
    ];
    for permission in refused {
        assert_eq!(fill(&fixture, Some(&named), permission), 0);
        assert!(fixture.requests().is_empty());
        assert_eq!(fixture.read("a.bin"), first);
    }

    assert_eq!(fill(&fixture, Some(&named), server(FOREIGN)), 1);

    assert_eq!(fixture.read("a.bin"), CONTENT);
    assert_eq!(fixture.read("changed.bin"), b"my work\n");
    assert_eq!(fixture.read("moved.bin"), first);
    assert_eq!(fixture.read("unnamed.bin"), other);
    assert!(!fixture.root().join("absent.bin").exists());
    assert_eq!(fixture.requests(), [[hash(CONTENT)]]);
    let status = get_repository_status(fixture.root().to_str().unwrap()).unwrap();
    let changed: Vec<_> = status.entries.iter().map(|entry| entry.path.as_str()).collect();
    assert_eq!(changed, ["changed.bin"]);

    assert_eq!(fill(&fixture, None, server(FOREIGN)), 2);
    assert_eq!(fixture.read("moved.bin"), CONTENT);
    assert_eq!(fixture.read("unnamed.bin"), OTHER_CONTENT);
    assert_eq!(fixture.read("changed.bin"), b"my work\n");
}

#[test]
fn a_filled_file_never_follows_a_link_out_of_the_repository() {
    let fixture = Fixture::new();
    with_served(fixture.root(), |served| served.offline = true);
    fixture.checkout(&[(".gitattributes", ATTRIBUTES), ("a.bin", &pointer_to(CONTENT))]);
    with_served(fixture.root(), |served| served.offline = false);
    fixture.serve(&hash(CONTENT), CONTENT);
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("target");
    fs::write(&target, pointer_to(CONTENT)).unwrap();
    fs::remove_file(fixture.root().join("a.bin")).unwrap();
    std::os::unix::fs::symlink(&target, fixture.root().join("a.bin")).unwrap();
    assert_eq!(fill(&fixture, None, None), 0);
    assert_eq!(fs::read(&target).unwrap(), pointer_to(CONTENT));
    assert!(fixture.root().join("a.bin").is_symlink());
}

#[test]
fn a_repository_named_server_is_offered_no_transfer_program() {
    let fixture = Fixture::new();
    fixture.configure("lfs.customtransfer.own.path", "own-program");
    asked_server(&fixture, b"[lfs]\n\turl = https://files.example.test/lfs\n");
    assert_eq!(fill(&fixture, None, Some(LfsPermission::Server(FOREIGN.to_owned()))), 1);
    with_served(fixture.root(), |served| assert_eq!(served.offered, [Vec::<String>::new()]));
}

#[test]
fn an_invalid_number_of_transfers_is_refused_by_name() {
    for value in ["0", "-1", "many", ""] {
        let fixture = Fixture::new();
        fixture.configure("lfs.concurrenttransfers", value);
        fixture.checkout(&[(".gitattributes", ATTRIBUTES), ("a.bin", &pointer_to(CONTENT))]);
        assert_eq!(fixture.left().len(), 1, "{value:?}");
        assert!(fixture.requests().is_empty(), "{value:?}");
    }
    let fixture = Fixture::new();
    fixture.configure("lfs.concurrenttransfers", " 3 ");
    fixture.serve(&hash(CONTENT), CONTENT);
    fixture.checkout(&[(".gitattributes", ATTRIBUTES), ("a.bin", &pointer_to(CONTENT))]);
    assert_eq!(fixture.read("a.bin"), CONTENT);
}

#[test]
fn a_checkout_over_ssh_and_a_rewritten_address_need_no_git_program() {
    if std::env::var_os(NO_GIT_CHILD).is_some() {
        assert_eq!(Command::new("git").output().unwrap_err().kind(), std::io::ErrorKind::NotFound);
        let fixture = Fixture::new();
        fixture.configure("url.git@forge.example.test:team/.insteadOf", "short:");
        fixture
            .repository
            .remote_set_url("origin", "git@forge.example.test:team/files.git")
            .unwrap();
        assert_eq!(
            asked_server(&fixture, b"[lfs]\n\turl = short:files.git\n").as_deref(),
            Some(SERVER)
        );
        assert_eq!(fixture.read("a.bin"), CONTENT);
        let fixture = Fixture::new();
        fixture.configure("url.https://files.example.test/.insteadOf", "files:");
        fixture.configure("lfs.url", "files:lfs");
        let asked = asked_server(&fixture, b"[lfs]\n\tfetchexclude = none\n");
        assert_eq!(asked.as_deref(), Some("https://files.example.test/lfs"));
        return;
    }
    let programs = tempfile::tempdir().unwrap();
    let output = test_support::test_process(&test_support::this_test())
        .env(NO_GIT_CHILD, "1")
        .env("PATH", programs.path())
        .output()
        .unwrap();
    test_support::assert_one_test_ran(&output);
}

#[test]
fn the_user_configuration_wins_and_an_http_remote_is_asked_over_http() {
    let fixture = Fixture::new();
    fixture.configure("lfs.url", "http://files.example.test/lfs");
    assert_eq!(
        asked_server(&fixture, b"[lfs]\n\turl = https://other.example.test/lfs\n").as_deref(),
        Some("http://files.example.test/lfs")
    );
    let fixture = Fixture::new();
    fixture.repository.remote_set_url("origin", "http://forge.example.test/team/files").unwrap();
    assert_eq!(
        asked_server(&fixture, b"[lfs]\n\tfetchexclude = none\n").as_deref(),
        Some("http://forge.example.test/team/files.git/info/lfs")
    );
}

#[test]
fn an_include_in_the_tracked_configuration_is_not_followed() {
    let fixture = Fixture::new();
    let outside = tempfile::tempdir().unwrap();
    let included = outside.path().join("included");
    fs::write(&included, "[lfs]\n\turl = https://included.example.test/lfs\n").unwrap();
    let tracked = format!("[include]\n\tpath = {}\n", included.display());
    assert_eq!(asked_server(&fixture, tracked.as_bytes()).as_deref(), Some(SERVER));
}

fn assert_halted(fixture: &Fixture, case: &str) {
    assert_eq!(fixture.read("a.bin"), pointer_to(CONTENT), "{case}");
    assert!(fixture.requests().is_empty(), "{case}");
    assert_eq!(fixture.left(), [left("a.bin", "lfs_download_settings_unreadable")], "{case}");
}

#[test]
fn an_unreadable_tracked_configuration_stops_the_download() {
    let large = [b"# ".as_slice(), &vec![b'x'; 2 * 1024 * 1024]].concat();
    let contents: [(&str, &[u8]); 3] =
        [("large", &large), ("not text", b"[lfs]\n\turl = \xff\n"), ("invalid", b"[lfs\n")];
    for (case, content) in contents {
        let fixture = Fixture::new();
        assert_eq!(asked_server(&fixture, content), None, "{case}");
        assert_halted(&fixture, case);
    }
    let link = |path: &Path| std::os::unix::fs::symlink("/dev/zero", path).unwrap();
    let pipe = |path: &Path| {
        let path = CString::new(path.as_os_str().as_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    };
    let directory = |path: &Path| fs::create_dir(path).unwrap();
    type Create<'a> = &'a dyn Fn(&Path);
    let places: [Create; 3] = [&link, &pipe, &directory];
    for (case, create) in ["link", "pipe", "directory"].into_iter().zip(places) {
        let fixture = Fixture::new();
        create(&fixture.root().join(".lfsconfig"));
        fixture.checkout(&[(".gitattributes", ATTRIBUTES), ("a.bin", &pointer_to(CONTENT))]);
        assert_halted(&fixture, case);
    }
}

fn chosen_agents(settings: &[(&str, &str)]) -> (Option<String>, Vec<String>) {
    let fixture = Fixture::new();
    for (key, value) in settings {
        fixture.configure(key, value);
    }
    fixture.serve(&hash(CONTENT), CONTENT);
    fixture.checkout(&[(".gitattributes", ATTRIBUTES), ("a.bin", &pointer_to(CONTENT))]);
    assert_eq!(fixture.read("a.bin"), CONTENT, "{settings:?}");
    with_served(fixture.root(), |served| {
        (served.standalone.pop().unwrap(), served.offered.pop().unwrap())
    })
}

// see NGG-4248
#[test]
fn transfer_programs_are_chosen_like_git_lfs_chooses_them() {
    type Setting<'a> = (&'a str, &'a str);
    type Case<'a> = (&'a [Setting<'a>], Option<&'a str>, &'a [&'a str]);
    const OWN: Setting = ("lfs.customtransfer.own.path", "own-program");
    const OTHER: Setting = ("lfs.customtransfer.Other.path", "other-program");
    const UPLOADS: Setting = ("lfs.customtransfer.own.direction", "upload");
    const ALONE: Setting = ("lfs.standalonetransferagent", "own");
    let full = format!("lfs.{SERVER}.standalonetransferagent");
    let cases: [Case; 10] = [
        (&[OWN], None, &["own"]),
        (&[OTHER, OWN], None, &["Other", "own"]),
        (&[OWN, UPLOADS], None, &[]),
        (&[OWN, ("lfs.basictransfersonly", "true")], None, &[]),
        (&[OWN, ALONE], Some("own"), &["own"]),
        (&[OWN, ALONE, UPLOADS], None, &[]),
        (&[OTHER, ALONE], None, &["Other"]),
        (&[OWN, (full.as_str(), "own")], Some("own"), &["own"]),
        (
            &[
                OWN,
                ("lfs.https://forge.example.test.standalonetransferagent", "own"),
                ("lfs.standalonetransferagent", "missing"),
            ],
            Some("own"),
            &["own"],
        ),
        (&[OWN, ("lfs.https://other.example.test.standalonetransferagent", "own")], None, &["own"]),
    ];
    for (settings, standalone, offered) in cases {
        let (chosen, agents) = chosen_agents(settings);
        assert_eq!(chosen.as_deref(), standalone, "{settings:?}");
        assert_eq!(agents, offered, "{settings:?}");
    }
}

#[test]
fn the_tracked_configuration_names_no_transfer_program() {
    let fixture = Fixture::new();
    let tracked = b"[lfs]\n\tstandalonetransferagent = own\n\
        [lfs \"customtransfer.own\"]\n\tpath = touch\n\targs = ran\n";
    assert_eq!(asked_server(&fixture, tracked).as_deref(), Some(SERVER));
    with_served(fixture.root(), |served| {
        assert_eq!(served.standalone, [None::<String>]);
        assert_eq!(served.offered, [Vec::<String>::new()]);
    });
}

#[test]
fn only_the_pure_ssh_transfer_is_refused() {
    for (setting, is_refused) in [("always", true), ("negotiate", false), ("never", false)] {
        let fixture = Fixture::new();
        let remote = "git@forge.example.test:team/files.git";
        fixture.repository.remote_set_url("origin", remote).unwrap();
        fixture.configure("lfs.sshtransfer", setting);
        fixture.serve(&hash(CONTENT), CONTENT);
        fixture.checkout(&[(".gitattributes", ATTRIBUTES), ("a.bin", &pointer_to(CONTENT))]);
        if is_refused {
            assert_eq!(fixture.left(), [left("a.bin", "lfs_download_transfer_unsupported")]);
            assert!(fixture.requests().is_empty());
        } else {
            assert_eq!(fixture.read("a.bin"), CONTENT, "{setting}");
        }
    }
}

fn staged_pointer(content: &[u8], settings: &[(&str, &str)]) -> Result<String, Error> {
    let fixture = Fixture::new();
    for (key, value) in settings {
        fixture.configure(&format!("lfs.extension.{key}"), value);
    }
    let root = fixture.root().to_str().unwrap();
    test_support::write_file(fixture.root(), ".gitattributes", ATTRIBUTES);
    test_support::write_file(fixture.root(), "a.bin", content);
    stage_file(root, ".gitattributes").unwrap();
    stage_file(root, "a.bin")?;
    let mut index = fixture.repository.index().unwrap();
    index.read(true).unwrap();
    let staged = index.get_path(Path::new("a.bin"), 0).unwrap().id;
    let staged = fixture.repository.find_blob(staged).unwrap().content().to_vec();
    Ok(String::from_utf8(staged).unwrap())
}

const DASH: (&str, &str) = ("dash.clean", "sed s/[[:space:]]/-/g");
const UPPER: (&str, &str) = ("upper.clean", "tr [:lower:] [:upper:]");
const CLEANED: &str = "oid sha256:6cce194f0b0896140660d06c906e6f66c36a267a15a76b52243678f03ed88555\n\
    size 10\n";

// see NGG-4248
#[test]
fn extensions_run_in_the_order_git_lfs_runs_them() {
    let dash_first = format!(
        "version https://git-lfs.github.com/spec/v1\n\
         ext-0-dash sha256:4d15f5c45a5524702b933cb4dcc1d1eababf9184df27866ef66a79266a43746e\n\
         ext-1-upper sha256:f4526cc992147b8ec09b09be1753501549ba59f46711b53eddc07396868fa919\n\
         {CLEANED}"
    );
    let upper_first = format!(
        "version https://git-lfs.github.com/spec/v1\n\
         ext-0-upper sha256:4d15f5c45a5524702b933cb4dcc1d1eababf9184df27866ef66a79266a43746e\n\
         ext-1-dash sha256:75ec60d67522396fb7ed6ea16cc56ed1ff7b8e7c8c60788686107c87f3e6b966\n\
         {CLEANED}"
    );
    let orders = [
        ("0", "1", &dash_first),
        ("3", "7", &dash_first),
        ("11", "12", &dash_first),
        (" 3 ", "7", &dash_first),
        ("1", "0", &upper_first),
        ("12", "3", &upper_first),
    ];
    for (dash, upper, expected) in orders {
        let settings = [DASH, UPPER, ("dash.priority", dash), ("upper.priority", upper)];
        let staged = staged_pointer(b"the large\n", &settings).unwrap();
        assert_eq!(&staged, expected, "{dash} {upper}");
    }
    let settings = [DASH, UPPER, ("dash.priority", "0"), ("upper.priority", "1")];
    assert_eq!(
        staged_pointer(b"large\n", &settings).unwrap(),
        "version https://git-lfs.github.com/spec/v1\n\
         ext-0-upper sha256:9bfce334a37bd1bc1d36b0370195b31fe9a9389dd43d0873891a3544ef1140a1\n\
         oid sha256:348cdb809f0c64b3c312252d2b84923021d6d9751ae2ebec2aacffbda59541b2\nsize 6\n"
    );
    assert_eq!(
        staged_pointer(b"LARGE\n", &settings).unwrap(),
        "version https://git-lfs.github.com/spec/v1\n\
         oid sha256:348cdb809f0c64b3c312252d2b84923021d6d9751ae2ebec2aacffbda59541b2\nsize 6\n"
    );
    let refused: [&[(&str, &str)]; 5] = [
        &[DASH, UPPER, ("dash.priority", "-1"), ("upper.priority", "7")],
        &[DASH, UPPER, ("dash.priority", "x"), ("upper.priority", "7")],
        &[DASH, UPPER],
        &[("dash.smudge", "cat"), ("dash.priority", "0")],
        &[("dash.clean", "false"), ("dash.priority", "0")],
    ];
    for settings in refused {
        assert!(staged_pointer(b"the large\n", settings).is_err(), "{settings:?}");
    }
}

// see NGG-4248
#[test]
fn a_skipped_download_leaves_even_stored_objects_as_pointers() {
    const PROCESS: &str = "git-lfs filter-process";
    const SMUDGE: &str = "git-lfs smudge -- %f";
    let cases = [
        (Some(PROCESS), SMUDGE, None, false),
        (Some("git lfs filter-process"), SMUDGE, None, false),
        (Some(PROCESS), "git-lfs smudge --skip -- %f", None, false),
        (Some("git-lfs filter-process --skip"), SMUDGE, None, true),
        (Some("git-lfs filter-process -s"), SMUDGE, None, true),
        (Some(PROCESS), SMUDGE, Some(("lfs.fetchexclude", "a.bin")), true),
        (Some(PROCESS), SMUDGE, Some(("lfs.fetchinclude", "b.bin")), true),
        (None, SMUDGE, None, false),
        (None, "git-lfs smudge --skip -- %f", None, true),
        (None, "git-lfs smudge -s -- %f", None, true),
        (None, SMUDGE, Some(("lfs.fetchexclude", "a.bin")), true),
        (None, SMUDGE, Some(("lfs.fetchinclude", "b.bin")), true),
    ];
    for (process, smudge, rule, skips) in cases {
        for is_stored in [true, false] {
            let case = format!("{process:?} {smudge} {rule:?} stored: {is_stored}");
            let fixture = Fixture::new();
            fixture.filter_with(process, smudge);
            if let Some((key, value)) = rule {
                fixture.configure(key, value);
            }
            fixture.assert_skips(is_stored, skips, &case);
        }
    }
}

#[test]
fn the_skip_variable_leaves_the_pointers() {
    if std::env::var_os(SKIP_CHILD).is_none() {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "lfs_fetch::the_skip_variable_leaves_the_pointers"])
            .env(SKIP_CHILD, "1")
            .env("GIT_LFS_SKIP_SMUDGE", "1")
            .output()
            .unwrap();
        let report = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success(), "{report}{}", String::from_utf8_lossy(&output.stderr));
        assert!(report.contains("1 passed"));
        return;
    }
    for process in [Some("git-lfs filter-process"), None] {
        for is_stored in [true, false] {
            let fixture = Fixture::new();
            fixture.filter_with(process, "git-lfs smudge -- %f");
            fixture.assert_skips(is_stored, true, &format!("{process:?} stored: {is_stored}"));
        }
    }
}

fn upload_folder(fixture: &Fixture) -> Vec<String> {
    let folder = fixture.repository.commondir().join("lfs/tmp");
    let entries = fs::read_dir(folder).unwrap();
    let names = entries.map(|entry| entry.unwrap().file_name().into_string().unwrap());
    names.filter(|name| name.starts_with("gitvane-lfs-upload-")).collect()
}

#[test]
fn an_uploaded_object_is_checked_and_fills_only_its_unchanged_pointers() {
    let fixture = Fixture::new();
    let pointer = pointer_to(CONTENT);
    fixture.checkout(&[
        (".gitattributes", ATTRIBUTES),
        ("a.bin", &pointer),
        ("changed.bin", &pointer),
        ("other.bin", &pointer_to(OTHER_CONTENT)),
    ]);
    fs::write(fixture.root().join("changed.bin"), b"mine").unwrap();
    let root = fixture.root().to_str().unwrap();
    let blob = file("a.bin", CONTENT).blob_oid;
    let (first, rest) = CONTENT.split_at(5);
    let mut wrong = rest.to_vec();
    wrong[0] ^= 1;
    let refusals: [(u64, &[u8]); 4] =
        [(4, rest), (6, rest), (5, wrong.as_slice()), (5, OTHER_CONTENT)];
    for (offset, bytes) in refusals {
        assert!(!receive_lfs_part(root, &blob, 0, first).unwrap());
        assert_eq!(upload_folder(&fixture).len(), 1);
        let error = receive_lfs_part(root, &blob, offset, bytes).unwrap_err();
        assert!(matches!(
            error,
            Error::LfsDownload { reason: LfsDownloadRefusal::ContentMismatch, .. }
        ));
        assert!(upload_folder(&fixture).is_empty(), "{offset}");
    }
    assert!(receive_lfs_part(root, &blob, 5, rest).is_err());
    assert!(!receive_lfs_part(root, &blob, 0, first).unwrap());
    retire_lfs_uploads(root).unwrap();
    let names = upload_folder(&fixture);
    assert_eq!(names.len(), 1, "a fresh upload may belong to another daemon");
    let upload = fixture.repository.commondir().join("lfs/tmp").join(&names[0]);
    let two_days = std::time::Duration::from_secs(2 * 24 * 60 * 60);
    let old = std::time::SystemTime::now() - two_days;
    fs::File::options().write(true).open(upload).unwrap().set_modified(old).unwrap();
    retire_lfs_uploads(root).unwrap();
    assert!(upload_folder(&fixture).is_empty());

    assert!(!receive_lfs_part(root, &blob, 0, first).unwrap());
    assert!(receive_lfs_part(root, &blob, 5, rest).unwrap());
    assert!(upload_folder(&fixture).is_empty());
    let filled = fill_stored_lfs_object(root, GitEnvironmentPolicy::ScrubInherited, &blob).unwrap();

    assert_eq!(filled, 1);
    assert_eq!(fixture.read("a.bin"), CONTENT);
    assert_eq!(fixture.read("changed.bin"), b"mine");
    assert_eq!(fixture.read("other.bin"), pointer_to(OTHER_CONTENT));
    assert!(receive_lfs_part(root, &blob, 0, &[]).unwrap());
}
