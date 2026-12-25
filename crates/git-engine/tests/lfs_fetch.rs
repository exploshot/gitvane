use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, Once};

use git_engine::{
    FailedObjects, GitEnvironmentPolicy, LeftPointer, LfsObject, LfsObjectSource, LfsServer,
    checkout_commit, configure_lfs_objects, get_repository_status, stage_file, store_lfs_object,
};
use git2::{FileMode, Oid, Repository, Signature};
use sha2::{Digest, Sha256};
use shared_errors::{Error, LfsDownloadRefusal};

const ATTRIBUTES: &[u8] = b"*.bin filter=lfs\n";
const CONTENT: &[u8] = b"the large content\n";
const OTHER_CONTENT: &[u8] = b"another large content\n";
const REMOTE: &str = "https://ada:secret@forge.example.test/team/files.git";
const SERVER: &str = "https://forge.example.test/team/files.git/info/lfs";
const TOO_LARGE: u64 = 1024 * 1024 * 1024 + 1;

#[derive(Default)]
struct Served {
    objects: HashMap<String, Vec<u8>>,
    offline: bool,
    requests: Vec<Vec<String>>,
    addresses: Vec<Option<String>>,
    locked: bool,
    left: Vec<(PathBuf, String)>,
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
            served
                .left
                .extend(files.into_iter().map(|file| (file.path, file.reason.code().to_owned())));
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

    fn assert_clean(&self) {
        let status = get_repository_status(self.root().to_str().unwrap()).unwrap();
        assert!(status.entries.is_empty(), "{:?}", status.entries);
    }

    fn configure(&self, key: &str, value: &str) {
        self.repository.config().unwrap().set_str(key, value).unwrap();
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
    fixture.configure("lfs.extension.upper.clean", "tr '[:lower:]' '[:upper:]'");
    fixture.configure("lfs.extension.upper.smudge", "tr '[:upper:]' '[:lower:]'");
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
    other.configure("lfs.extension.upper.clean", "tr '[:lower:]' '[:upper:]'");
    other.configure("lfs.extension.upper.smudge", "tr '[:upper:]' '[:lower:]'");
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
fn the_tracked_configuration_names_only_an_https_server_without_a_sign_in() {
    let fixture = Fixture::new();
    let named = b"[lfs]\n\turl = https://mallory:token@files.example.test/lfs\n";
    assert_eq!(asked_server(&fixture, named).as_deref(), Some("https://files.example.test/lfs"));

    let refused_urls = [
        "http://files.example.test/lfs",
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
    }
}

#[test]
fn plain_http_is_used_only_for_an_http_remote_or_the_user_configuration() {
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
    let fixture = Fixture::new();
    fixture.repository.remote_set_url("origin", "http://forge.example.test/team/files").unwrap();
    assert_eq!(asked_server(&fixture, b"[lfs]\n\turl = http://other.example.test/lfs\n"), None);
}
