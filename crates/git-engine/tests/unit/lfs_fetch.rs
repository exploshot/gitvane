use std::sync::Mutex;

use git2::{Index, IndexEntry, IndexTime, Tree};

use super::*;
use crate::worktree_update::fetch_missing_lfs_objects;

const FILES: [&str; 16] = [
    "!n.bin",
    "#h.bin",
    "[x].bin",
    "a.jpg.txt",
    "foo1.bin",
    "images/a.bin",
    "images/deep/a.bin",
    "images/foo1.bin",
    "images/foodir/x.bin",
    "images2/z.bin",
    "media/a.jpg",
    "media/excessive/b.jpg",
    "other/x/y.bin",
    "src/images/a.bin",
    "top.bin",
    "with space/a b.bin",
];
const BELOW_IMAGES: [&str; 4] =
    ["images/a.bin", "images/deep/a.bin", "images/foo1.bin", "images/foodir/x.bin"];
const IN_ANY_IMAGES: [&str; 5] = [
    "images/a.bin",
    "images/deep/a.bin",
    "images/foo1.bin",
    "images/foodir/x.bin",
    "src/images/a.bin",
];
const EVERY_A: [&str; 3] = ["images/a.bin", "images/deep/a.bin", "src/images/a.bin"];

// see NGG-4248
const INCLUDED: [(&str, &[&str]); 47] = [
    ("", &FILES),
    (" ", &FILES),
    ("images", &IN_ANY_IMAGES),
    ("images/", &IN_ANY_IMAGES),
    ("**/images/", &IN_ANY_IMAGES),
    ("im?ges", &IN_ANY_IMAGES),
    ("/images", &BELOW_IMAGES),
    ("/images/", &BELOW_IMAGES),
    ("//images", &BELOW_IMAGES),
    ("images/*", &BELOW_IMAGES),
    ("images/**", &BELOW_IMAGES),
    ("images/foo*", &["images/foo1.bin", "images/foodir/x.bin"]),
    ("*.jpg", &["media/a.jpg", "media/excessive/b.jpg"]),
    (".jpg", &[]),
    ("a.bin", &EVERY_A),
    ("a.bin,", &EVERY_A),
    ("**/a.bin", &EVERY_A),
    ("/a.bin", &[]),
    ("*/a.bin", &["images/a.bin"]),
    ("images/*/a.bin", &["images/deep/a.bin"]),
    ("images//a.bin", &["images/a.bin"]),
    ("images\\a.bin", &["images/a.bin"]),
    ("images\\\\a.bin", &[]),
    ("images\\deep", &["images/deep/a.bin"]),
    ("deep", &["images/deep/a.bin"]),
    ("images/deep", &["images/deep/a.bin"]),
    ("images/deep/a.bin", &["images/deep/a.bin"]),
    ("foo*", &["foo1.bin", "images/foo1.bin", "images/foodir/x.bin"]),
    ("MEDIA", &[]),
    ("x/y.bin", &[]),
    ("other/x", &["other/x/y.bin"]),
    ("other/**/y.bin", &["other/x/y.bin"]),
    ("with space", &["with space/a b.bin"]),
    (",", &[]),
    ("/", &[]),
    (".", &[]),
    ("./images", &[]),
    ("./top.bin", &[]),
    ("top.bin/", &["top.bin"]),
    ("**", &FILES),
    ("*/", &FILES),
    ("*,!images", &FILES),
    ("!images", &[]),
    ("!n.bin", &["!n.bin"]),
    ("\\!n.bin", &["!n.bin"]),
    ("#h.bin", &["#h.bin"]),
    ("\\[x\\].bin", &["[x].bin"]),
];
const KEPT: [(&str, &str, &[&str]); 8] = [
    ("", "images", &IN_ANY_IMAGES),
    ("", "images/deep/", &["images/deep/a.bin"]),
    ("", "top.bin/", &["top.bin"]),
    ("", ",", &[]),
    ("", " ", &[]),
    ("", "!images", &[]),
    ("", "*,!images", &FILES),
    ("*", "media/excessive", &["media/excessive/b.jpg"]),
];

fn downloaded(repo: &Repository, include: &str, exclude: &str) -> Vec<&'static str> {
    let mut config = repo.config().unwrap();
    config.set_str(FETCH_INCLUDE, include).unwrap();
    config.set_str(FETCH_EXCLUDE, exclude).unwrap();
    let rules = FetchRules::read(repo, &config, &[]).unwrap();
    FILES.into_iter().filter(|path| !rules.declines(Path::new(path))).collect()
}

#[test]
fn the_include_and_exclude_lists_select_the_files_git_lfs_selects() {
    test_support::isolate_ambient_git_config();
    let (_directory, repo) = test_support::repository();
    let mut config = repo.config().unwrap();
    config.set_bool(IGNORE_CASE, false).unwrap();
    for (include, expected) in INCLUDED {
        assert_eq!(downloaded(&repo, include, ""), expected, "include {include:?}");
    }
    for (include, exclude, kept) in KEPT {
        let expected: Vec<_> = FILES.into_iter().filter(|path| !kept.contains(path)).collect();
        assert_eq!(downloaded(&repo, include, exclude), expected, "exclude {exclude:?}");
    }
    let both = ["images/a.bin", "images/deep/a.bin", "images/foo1.bin", "images/foodir/x.bin"];
    assert_eq!(downloaded(&repo, " /images , top.bin ", ""), [&both[..], &["top.bin"]].concat());
    config.set_bool(IGNORE_CASE, true).unwrap();
    assert_eq!(downloaded(&repo, "IMAGES", ""), IN_ANY_IMAGES);
    assert_eq!(downloaded(&repo, "A.BIN", ""), EVERY_A);
}

#[test]
fn an_extension_command_is_split_into_words_without_a_shell() {
    let extension = Extension {
        name: "own".to_owned(),
        clean: Some("program  $HOME * 'a b' x%f.y".to_owned()),
        smudge: Some("  ".to_owned()),
        priority: 0,
    };
    let path = Path::new("with space/it's.bin");
    assert_eq!(
        extension.clean(path).unwrap(),
        r"'program' '$HOME' '*' ''\''a' 'b'\''' 'xwith space/it'\''s.bin.y' "
    );
    assert!(extension.smudge(path).is_err());
}

fn object(number: usize, size: u64) -> LfsObject {
    LfsObject::named_by(&crate::lfs_pointer::LfsPointer { oid: format!("{number:064x}"), size })
}

#[test]
fn objects_that_would_fill_the_disk_are_refused() {
    let mut fetches = LfsFetches::default();
    let free = FREE_SPACE_RESERVE + 100 * COPIES_PER_OBJECT;
    let admitted = fetches.admit(vec![object(1, 60), object(2, 60), object(3, 40)], free);
    assert_eq!(admitted, [object(1, 60), object(3, 40)]);
    let refused = fetches.known_failure(&object(2, 60)).unwrap();
    assert_eq!(refused.code(), "lfs_download_store_full");
    let admitted = LfsFetches::default().admit(vec![object(1, 1)], FREE_SPACE_RESERVE);
    assert!(admitted.is_empty());
}

static REQUESTS: Mutex<Vec<(PathBuf, usize)>> = Mutex::new(Vec::new());

struct CountingSource;

impl LfsObjectSource for CountingSource {
    fn fetch(
        &self,
        server: &Arc<LfsServer>,
        objects: &[LfsObject],
        _stopped: &AtomicBool,
    ) -> Result<FailedObjects, Error> {
        REQUESTS.lock().unwrap().push((server.repo_path().into(), objects.len()));
        Ok(Vec::new())
    }

    fn left_as_pointers(&self, _repo_path: &Path, _files: Vec<LeftPointer>) {}
}

fn tree_of<'a>(repo: &'a Repository, files: &[(&str, &[u8])]) -> Tree<'a> {
    let mut index = Index::new().unwrap();
    for (path, content) in files {
        let entry = IndexEntry {
            ctime: IndexTime::new(0, 0),
            mtime: IndexTime::new(0, 0),
            dev: 0,
            ino: 0,
            mode: 0o100_644,
            uid: 0,
            gid: 0,
            file_size: 0,
            id: repo.blob(content).unwrap(),
            flags: 0,
            flags_extended: 0,
            path: path.as_bytes().to_vec(),
        };
        index.add(&entry).unwrap();
    }
    repo.find_tree(index.write_tree_to(repo).unwrap()).unwrap()
}

#[test]
fn the_missing_objects_of_several_trees_are_fetched_in_one_request() {
    test_support::isolate_ambient_git_config();
    configure_lfs_objects(Arc::new(CountingSource)).unwrap();
    let (directory, repo) = test_support::repository();
    let mut config = repo.config().unwrap();
    config.set_str("filter.lfs.process", "git-lfs filter-process").unwrap();
    repo.remote("origin", "https://forge.example.test/team/files.git").unwrap();
    let pointer = |number: usize| {
        format!("version https://git-lfs.github.com/spec/v1\noid sha256:{number:064x}\nsize 1\n")
            .into_bytes()
    };
    let attributes: (&str, &[u8]) = (".gitattributes", b"*.bin filter=lfs\n");
    let (first, second, third) = (pointer(1), pointer(2), pointer(3));
    let ours = tree_of(&repo, &[attributes, ("a.bin", &first), ("in/b.bin", &second)]);
    let theirs = tree_of(&repo, &[attributes, ("a.bin", &second), ("c.bin", &third)]);
    let environment = GitEnvironmentPolicy::ScrubInherited;
    fetch_missing_lfs_objects(&repo, environment, &[&ours, &theirs]).unwrap();
    let root = directory.path().canonicalize().unwrap();
    let requests = REQUESTS.lock().unwrap();
    let own: Vec<_> = requests
        .iter()
        .filter(|(path, _)| path.canonicalize().unwrap() == root)
        .map(|(_, count)| *count)
        .collect();
    assert_eq!(own, [3]);
}
