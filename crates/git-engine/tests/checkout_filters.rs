use std::{
    fs,
    path::{Path, PathBuf},
};

use git_engine::{GitEnvironmentPolicy, checkout_branch, checkout_commit};
use git2::{FileMode, Oid, Repository, Signature};
use shared_types::CheckoutRequest;

pub(crate) const PROCESS_FILTER: &str = r#"import sys
from pathlib import Path
state = Path(__file__).parent
i, o = sys.stdin.buffer, sys.stdout.buffer
def section():
    packets = []
    while True:
        header = i.read(4)
        if not header or header == b'0000':
            return packets
        packets.append(i.read(int(header, 16) - 4))
def send(data):
    for offset in range(0, len(data), 65516):
        part = data[offset:offset + 65516]
        o.write(('%04x' % (len(part) + 4)).encode() + part)
def flush():
    o.write(b'0000')
    o.flush()
section()
send(b'git-filter-server\n')
send(b'version=2\n')
flush()
section()
send(b'capability=clean\n')
send(b'capability=smudge\n')
send(b'capability=delay\n')
flush()
pending = {}
while True:
    headers = section()
    if not headers:
        break
    with open(state / 'filter-requests', 'ab') as log:
        log.write(b''.join(headers))
    if b'command=list_available_blobs\n' in headers:
        for path in pending:
            send(b'pathname=' + path + b'\n')
        flush()
        send(b'status=success\n')
        flush()
        continue
    content = b''.join(section())
    path, = [line[len(b'pathname='):-1] for line in headers if line.startswith(b'pathname=')]
    if b'command=smudge\n' in headers:
        if b'can-delay=1\n' in headers:
            pending[path] = content.upper()
            send(b'status=delayed\n')
            flush()
            continue
        content = pending.pop(path) if path in pending else content.upper()
        if (state / 'filter-fail').exists():
            send(b'status=error\n')
            flush()
            continue
    else:
        content = content.lower()
    send(b'status=success\n')
    flush()
    send(content)
    flush()
    flush()
"#;

struct Fixture {
    directory: tempfile::TempDir,
    repository: Repository,
}

impl Fixture {
    fn new(path: &str, filtered: bool) -> Self {
        Self::with_attributes(path, filtered, filtered)
    }

    fn with_attributes(path: &str, base_attributes: bool, target_attributes: bool) -> Self {
        test_support::isolate_ambient_git_config();
        let (directory, repository) = test_support::repository();
        let signature = Signature::now("Checkout filter", "checkout@example.test").unwrap();
        let mut builder = repository.treebuilder(None).unwrap();
        if base_attributes {
            let attributes = repository.blob(b"*.txt filter=upper\n").unwrap();
            builder.insert(".gitattributes", attributes, FileMode::Blob.into()).unwrap();
        }
        let base_blob = repository.blob(b"base\n").unwrap();
        builder.insert(path, base_blob, FileMode::Blob.into()).unwrap();
        let base_tree = repository.find_tree(builder.write().unwrap()).unwrap();
        let base = repository
            .commit(Some("HEAD"), &signature, &signature, "base", &base_tree, &[])
            .unwrap();
        let mut index = repository.index().unwrap();
        index.read_tree(&base_tree).unwrap();
        index.write().unwrap();
        if base_attributes {
            fs::write(directory.path().join(".gitattributes"), b"*.txt filter=upper\n").unwrap();
        }
        fs::write(directory.path().join(path), b"base\n").unwrap();
        if target_attributes {
            let attributes = repository.blob(b"*.txt filter=upper\n").unwrap();
            builder.insert(".gitattributes", attributes, FileMode::Blob.into()).unwrap();
        }
        let target_blob = repository.blob(b"target\n").unwrap();
        builder.insert(path, target_blob, FileMode::Blob.into()).unwrap();
        let target_tree = repository.find_tree(builder.write().unwrap()).unwrap();
        let parent = repository.find_commit(base).unwrap();
        let target = repository
            .commit(None, &signature, &signature, "target", &target_tree, &[&parent])
            .unwrap();
        repository.branch("topic", &repository.find_commit(target).unwrap(), false).unwrap();
        if base_attributes || target_attributes {
            let mut config = repository.config().unwrap();
            config.set_str("filter.upper.smudge", "tr '[:lower:]' '[:upper:]'").unwrap();
            config.set_str("filter.upper.clean", "tr '[:upper:]' '[:lower:]'").unwrap();
        }
        drop((builder, base_tree, target_tree, parent, index));
        Self { directory, repository }
    }

    fn add_removed_paths(&self) {
        let parent = self.repository.head().unwrap().peel_to_commit().unwrap();
        let mut docs = self.repository.treebuilder(None).unwrap();
        let blob = self.repository.blob(b"original\n").unwrap();
        for name in ["x", "y"] {
            docs.insert(name, blob, FileMode::Blob.into()).unwrap();
        }
        let mut root = self.repository.treebuilder(Some(&parent.tree().unwrap())).unwrap();
        root.insert("docs", docs.write().unwrap(), FileMode::Tree.into()).unwrap();
        root.insert("z", blob, FileMode::Blob.into()).unwrap();
        let tree = self.repository.find_tree(root.write().unwrap()).unwrap();
        let signature = Signature::now("Checkout filter", "checkout@example.test").unwrap();
        self.repository
            .commit(Some("HEAD"), &signature, &signature, "removed paths", &tree, &[&parent])
            .unwrap();
        let mut index = self.repository.index().unwrap();
        index.read_tree(&tree).unwrap();
        index.write().unwrap();
        fs::create_dir(self.directory.path().join("docs")).unwrap();
        for path in ["docs/x", "docs/y", "z"] {
            fs::write(self.directory.path().join(path), b"original\n").unwrap();
        }
        assert!(index.iter().count() >= 5);
    }

    fn commit_entries(&self, reference: &str, entries: &[(&str, Option<(Oid, FileMode)>)]) -> Oid {
        let parent = self.repository.revparse_single(reference).unwrap().peel_to_commit().unwrap();
        let mut builder = self.repository.treebuilder(Some(&parent.tree().unwrap())).unwrap();
        for (path, entry) in entries {
            match entry {
                Some((id, mode)) => {
                    builder.insert(*path, *id, (*mode).into()).unwrap();
                }
                None => {
                    builder.remove(*path).unwrap();
                }
            }
        }
        let tree = self.repository.find_tree(builder.write().unwrap()).unwrap();
        let signature = Signature::now("Checkout filter", "checkout@example.test").unwrap();
        let id = self
            .repository
            .commit(Some(reference), &signature, &signature, "entries", &tree, &[&parent])
            .unwrap();
        if reference == "HEAD" {
            let mut index = self.repository.index().unwrap();
            index.read_tree(&tree).unwrap();
            index.write().unwrap();
        }
        id
    }

    fn symlink(&self, target: Option<&str>) {
        let original = self.repository.blob(b"original").unwrap();
        self.commit_entries("HEAD", &[("link", Some((original, FileMode::Link)))]);
        std::os::unix::fs::symlink("original", self.directory.path().join("link")).unwrap();
        let entry =
            target.map(|target| (self.repository.blob(target.as_bytes()).unwrap(), FileMode::Link));
        self.commit_entries("refs/heads/topic", &[("link", Some((original, FileMode::Link)))]);
        self.commit_entries("refs/heads/topic", &[("link", entry)]);
    }

    fn process_filter(&self) {
        fs::write(self.repository.path().join("checkout-filter.py"), PROCESS_FILTER).unwrap();
        let mut config = self.repository.config().unwrap();
        config.set_str("filter.upper.process", "python3 .git/checkout-filter.py").unwrap();
        config.set_bool("filter.upper.required", true).unwrap();
    }

    fn path(&self) -> &str {
        self.directory.path().to_str().unwrap()
    }

    fn checkout(&self) -> Result<shared_types::CheckoutOutcome, shared_errors::Error> {
        checkout_branch(
            self.path(),
            &CheckoutRequest { target: "topic".into() },
            GitEnvironmentPolicy::ScrubInherited,
        )
    }
}

#[test]
fn checkout_branch_changes_lfs_pointer_and_submodule_commit() {
    let fixture = Fixture::new("file.txt", true);
    let child_path = fixture.directory.path().join("child");
    let child = Repository::init(&child_path).unwrap();
    let signature = Signature::now("Submodule", "submodule@example.test").unwrap();
    let tree = child.find_tree(child.treebuilder(None).unwrap().write().unwrap()).unwrap();
    let first = child.commit(Some("HEAD"), &signature, &signature, "first", &tree, &[]).unwrap();
    let second = child
        .commit(
            None,
            &signature,
            &signature,
            "second",
            &tree,
            &[&child.find_commit(first).unwrap()],
        )
        .unwrap();
    let attributes = fixture.repository.blob(b"*.txt filter=lfs\n").unwrap();
    let pointer = |oid: &str, size| {
        format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize {size}\n")
    };
    let base = pointer(&"a".repeat(64), 5);
    let target = pointer(&"b".repeat(64), 7);
    fixture.commit_entries(
        "HEAD",
        &[
            (".gitattributes", Some((attributes, FileMode::Blob))),
            ("file.txt", Some((fixture.repository.blob(base.as_bytes()).unwrap(), FileMode::Blob))),
            ("child", Some((first, FileMode::Commit))),
        ],
    );
    fixture.commit_entries(
        "refs/heads/topic",
        &[
            (".gitattributes", Some((attributes, FileMode::Blob))),
            (
                "file.txt",
                Some((fixture.repository.blob(target.as_bytes()).unwrap(), FileMode::Blob)),
            ),
            ("child", Some((second, FileMode::Commit))),
        ],
    );
    fs::write(fixture.directory.path().join(".gitattributes"), b"*.txt filter=lfs\n").unwrap();
    fs::write(fixture.directory.path().join("file.txt"), base).unwrap();
    let mut config = fixture.repository.config().unwrap();
    config.set_str("filter.lfs.clean", "cat").unwrap();
    config.set_str("filter.lfs.smudge", "cat >/dev/null; printf 'target\\n'").unwrap();
    config.set_bool("filter.lfs.required", true).unwrap();
    let exclude = child.path().join("info/exclude");
    fs::create_dir_all(exclude.parent().unwrap()).unwrap();
    fs::write(exclude, b"keep\n").unwrap();
    fs::write(child_path.join("keep"), b"submodule data\n").unwrap();
    fixture.checkout().unwrap();
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"target\n");
    let mut index = fixture.repository.index().unwrap();
    index.read(true).unwrap();
    assert_eq!(index.get_path(Path::new("child"), 0).unwrap().id, second);
    assert_eq!(child.head().unwrap().target(), Some(first));
    assert_eq!(fs::read(child_path.join("keep")).unwrap(), b"submodule data\n");
}

#[test]
fn rollback_restores_symlinks_and_file_modes() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new("file.txt", true);
    fixture.symlink(Some("replacement"));
    fs::set_permissions(
        fixture.directory.path().join("file.txt"),
        fs::Permissions::from_mode(0o640),
    )
    .unwrap();
    let mut config = fixture.repository.config().unwrap();
    config
        .set_str(
            "filter.upper.smudge",
            "printf corrupted > file.txt; rm -f link; ln -s hostile link; false",
        )
        .unwrap();
    config.set_bool("filter.upper.required", true).unwrap();
    assert!(matches!(fixture.checkout(), Err(shared_errors::Error::CheckoutFilterFailed { .. })));
    assert_eq!(
        fs::read_link(fixture.directory.path().join("link")).unwrap(),
        Path::new("original")
    );
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"base\n");
    assert_eq!(
        fs::metadata(fixture.directory.path().join("file.txt")).unwrap().permissions().mode()
            & 0o777,
        0o640
    );
}

#[test]
fn filtered_checkout_refuses_staged_changes_without_overwriting_them() {
    let fixture = Fixture::new("file.txt", true);
    let mut index = fixture.repository.index().unwrap();
    let mut entry = index.get_path(Path::new("file.txt"), 0).unwrap();
    let staged = fixture.repository.blob(b"staged\n").unwrap();
    entry.id = staged;
    index.add(&entry).unwrap();
    index.write().unwrap();
    assert!(matches!(
        fixture.checkout(),
        Err(shared_errors::Error::Git { operation: "checkout_refused", .. })
    ));
    index.read(true).unwrap();
    assert_eq!(index.get_path(Path::new("file.txt"), 0).unwrap().id, staged);
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"base\n");
}

#[test]
fn filtered_checkout_from_an_unborn_head_keeps_a_staged_file() {
    let fixture = Fixture::new("file.txt", true);
    fixture.repository.set_head("refs/heads/unborn").unwrap();
    for path in [".gitattributes", "file.txt"] {
        fs::remove_file(fixture.directory.path().join(path)).unwrap();
    }
    let staged = fixture.directory.path().join("staged.md");
    fs::write(&staged, b"staged\n").unwrap();
    let mut index = fixture.repository.index().unwrap();
    index.clear().unwrap();
    index.add_path(Path::new("staged.md")).unwrap();
    index.write().unwrap();

    fixture.checkout().unwrap();

    assert_eq!(fs::read(&staged).unwrap(), b"staged\n");
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"TARGET\n");
    index.read(true).unwrap();
    assert!(index.get_path(Path::new("staged.md"), 0).is_some());
}

#[test]
fn filtered_checkout_refuses_ignored_untracked_collisions() {
    let fixture = Fixture::new("file.txt", true);
    let parent = fixture.repository.head().unwrap().peel_to_commit().unwrap();
    let mut builder = fixture.repository.treebuilder(Some(&parent.tree().unwrap())).unwrap();
    builder.remove("file.txt").unwrap();
    let tree = fixture.repository.find_tree(builder.write().unwrap()).unwrap();
    let signature = Signature::now("Checkout filter", "checkout@example.test").unwrap();
    fixture
        .repository
        .commit(Some("HEAD"), &signature, &signature, "remove path", &tree, &[&parent])
        .unwrap();
    let mut index = fixture.repository.index().unwrap();
    index.read_tree(&tree).unwrap();
    index.write().unwrap();
    fs::write(fixture.directory.path().join(".gitignore"), b"file.txt\n").unwrap();
    assert!(matches!(
        fixture.checkout(),
        Err(shared_errors::Error::Git { operation: "checkout_refused", .. })
    ));
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"base\n");
}

#[test]
fn checkout_branch_required_filter_failure_never_writes_raw_target() {
    let fixture = Fixture::new("file.txt", true);
    fixture.add_removed_paths();
    let previous = fixture.repository.head().unwrap().target();
    let mut config = fixture.repository.config().unwrap();
    config.set_str("filter.upper.smudge", "rm -rf docs; false").unwrap();
    config.set_bool("filter.upper.required", true).unwrap();
    let error = fixture.checkout().unwrap_err();
    assert!(matches!(error, shared_errors::Error::CheckoutFilterFailed { .. }));
    assert_eq!(fixture.repository.head().unwrap().target(), previous);
    for path in ["docs/x", "docs/y", "z"] {
        assert_eq!(fs::read(fixture.directory.path().join(path)).unwrap(), b"original\n");
    }
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"base\n");
    assert_eq!(
        fixture.repository.index().unwrap().write_tree().unwrap(),
        fixture.repository.head().unwrap().peel_to_tree().unwrap().id()
    );
}

#[test]
fn rollback_reports_every_blocked_path_and_restores_the_remaining_entries() {
    let fixture = Fixture::new("file.txt", true);
    fixture.add_removed_paths();
    let outside = fixture.directory.path().join("outside");
    fs::create_dir(&outside).unwrap();
    for path in ["x", "y"] {
        fs::write(outside.join(path), b"untouched\n").unwrap();
    }
    let mut config = fixture.repository.config().unwrap();
    config.set_str("filter.upper.smudge", "rm -rf docs; ln -s outside docs; false").unwrap();
    config.set_bool("filter.upper.required", true).unwrap();
    let shared_errors::Error::CheckoutFilterPartial { detail } = fixture.checkout().unwrap_err()
    else {
        panic!("expected partial recovery");
    };
    assert!(detail.contains("docs/x:"), "{detail}");
    assert!(detail.contains("docs/y:"), "{detail}");
    assert_eq!(fs::read(fixture.directory.path().join("z")).unwrap(), b"original\n");
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"base\n");
    for path in ["x", "y"] {
        assert_eq!(fs::read(outside.join(path)).unwrap(), b"untouched\n");
    }
    let (_, saved) = detail.rsplit_once("; backup: ").unwrap();
    let saved = fs::read_dir(saved).unwrap().map(|entry| entry.unwrap().path()).collect::<Vec<_>>();
    assert!(saved.len() >= 2);
    let originals = saved.iter().filter(|path| fs::read(path).unwrap() == b"original\n").count();
    assert_eq!(originals, 2);
}

#[test]
fn checkout_branch_quotes_filter_path_as_git_does() {
    let path = "a' ; $(touch injected) ; file.txt";
    let fixture = Fixture::new(path, true);
    fixture
        .repository
        .config()
        .unwrap()
        .set_str("filter.upper.smudge", "printf '%s' %f > seen-path; tr '[:lower:]' '[:upper:]'")
        .unwrap();
    fixture.checkout().unwrap();
    assert_eq!(fs::read(fixture.directory.path().join(path)).unwrap(), b"TARGET\n");
    assert_eq!(fs::read_to_string(fixture.directory.path().join("seen-path")).unwrap(), path);
    assert!(!fixture.directory.path().join("injected").exists());
}

#[test]
fn checkout_uses_process_protocol_before_smudge_and_cleans_on_the_next_checkout() {
    let fixture = Fixture::new("file.txt", true);
    let base = fixture.repository.head().unwrap().target().unwrap();
    fixture.process_filter();
    let mut config = fixture.repository.config().unwrap();
    config.set_str("filter.upper.smudge", "false").unwrap();
    fixture.checkout().unwrap();
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"TARGET\n");
    let requests = fs::read_to_string(fixture.repository.path().join("filter-requests")).unwrap();
    assert!(requests.contains("can-delay=1\n"));
    assert!(requests.contains("command=list_available_blobs\n"));
    checkout_commit(fixture.path(), &base.to_string(), GitEnvironmentPolicy::ScrubInherited)
        .unwrap();
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"BASE\n");
    fs::write(fixture.directory.path().join("file.txt"), b"EDIT\n").unwrap();
    assert!(matches!(
        fixture.checkout(),
        Err(shared_errors::Error::Git { operation: "checkout_refused", .. })
    ));
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"EDIT\n");
}

#[test]
fn delayed_filter_failure_rolls_back_directory_file_transitions() {
    for directory_first in [true, false] {
        let fixture = Fixture::new("z.txt", true);
        fixture.process_filter();
        let original = fixture.repository.blob(b"original\n").unwrap();
        let changed = fixture.repository.blob(b"changed\n").unwrap();
        let directory = |blob| {
            let mut child = fixture.repository.treebuilder(None).unwrap();
            child.insert("child", blob, FileMode::Blob.into()).unwrap();
            let mut parent = fixture.repository.treebuilder(None).unwrap();
            parent.insert("nested", child.write().unwrap(), FileMode::Tree.into()).unwrap();
            (parent.write().unwrap(), FileMode::Tree)
        };
        let (before, after) = if directory_first {
            (directory(original), (changed, FileMode::Blob))
        } else {
            ((original, FileMode::Blob), directory(changed))
        };
        fixture.commit_entries("HEAD", &[("node", Some(before))]);
        fixture.commit_entries("refs/heads/topic", &[("node", Some(after))]);
        let original_path = if directory_first { "node/nested/child" } else { "node" };
        test_support::write_file(fixture.directory.path(), original_path, b"original\n");
        fs::write(fixture.directory.path().join("z.txt"), b"BASE\n").unwrap();
        let keep = fixture.repository.blob(b"keep\n").unwrap();
        fixture.commit_entries("HEAD", &[("keep", Some((keep, FileMode::Blob)))]);
        fixture.commit_entries("refs/heads/topic", &[("keep", Some((keep, FileMode::Blob)))]);
        fs::write(fixture.directory.path().join("keep"), b"local edits\n").unwrap();
        fs::write(fixture.repository.path().join("filter-fail"), b"").unwrap();
        let head = fixture.repository.head().unwrap().target();
        assert!(matches!(
            fixture.checkout(),
            Err(shared_errors::Error::CheckoutFilterFailed { .. })
        ));

        assert_eq!(fixture.repository.head().unwrap().target(), head);
        assert_eq!(fs::read(fixture.directory.path().join(original_path)).unwrap(), b"original\n");
        assert_eq!(fs::read(fixture.directory.path().join("z.txt")).unwrap(), b"BASE\n");
        assert_eq!(fs::read(fixture.directory.path().join("keep")).unwrap(), b"local edits\n");
        let mut index = fixture.repository.index().unwrap();
        index.read(true).unwrap();
        assert_eq!(
            index.write_tree().unwrap(),
            fixture.repository.head().unwrap().peel_to_tree().unwrap().id()
        );
        let requests =
            fs::read_to_string(fixture.repository.path().join("filter-requests")).unwrap();
        assert!(requests.contains("can-delay=1\n"));
        assert!(requests.contains("command=list_available_blobs\n"));
    }
}

#[test]
fn filtered_checkout_preserves_untracked_files_and_refuses_dirty_commit_checkout() {
    let fixture = Fixture::new("file.txt", true);
    fs::write(fixture.directory.path().join("untracked"), b"keep\n").unwrap();
    fixture.checkout().unwrap();
    assert_eq!(fs::read(fixture.directory.path().join("untracked")).unwrap(), b"keep\n");
    fs::write(fixture.directory.path().join("file.txt"), b"edited\n").unwrap();
    let error = checkout_commit(
        fixture.path(),
        &fixture.repository.head().unwrap().target().unwrap().to_string(),
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(error, shared_errors::Error::Git { operation: "checkout_refused", .. }));
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"edited\n");
}

#[test]
fn global_lfs_without_attributes_preserves_git_operations() {
    const CHILD: &str = "GITVANE_GLOBAL_LFS_DIRECTORY";
    if let Some(root) = std::env::var_os(CHILD) {
        test_support::isolate_ambient_git_config();
        unsafe {
            git2::opts::set_search_path(git2::ConfigLevel::Global, PathBuf::from(root)).unwrap();
        }
        let fixture = Fixture::new("file.txt", false);
        assert_eq!(
            fixture.repository.config().unwrap().get_string("filter.lfs.smudge").unwrap(),
            "git-lfs smudge -- %f"
        );
        assert!(
            fixture.repository.index().unwrap().get_path(Path::new(".gitattributes"), 0).is_none()
        );
        fs::write(fixture.directory.path().join("file.txt"), b"edited\n").unwrap();
        git_engine::restore_paths(fixture.path(), &["file.txt".into()], false, &[]).unwrap();
        assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"base\n");
        let base = fixture.repository.head().unwrap().target().unwrap();
        fixture.checkout().unwrap();
        assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"target\n");
        checkout_commit(fixture.path(), &base.to_string(), GitEnvironmentPolicy::ScrubInherited)
            .unwrap();
        assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"base\n");
        super::rebase_application::completed_rebase_updates_branch_index_worktree_and_removes_recovery_refs();
        super::rebase_application::completed_rebase_under_a_repository_binding_updates_the_source();
        super::stack_restack::apply_moves_every_linear_ref_and_refreshes_a_clean_checkout();
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let global = directory.path().join(".gitconfig");
    fs::write(&global, "[filter \"lfs\"]\n smudge = git-lfs smudge -- %f\n process = git-lfs filter-process\n clean = git-lfs clean -- %f\n required = true\n").unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "checkout_filters::global_lfs_without_attributes_preserves_git_operations",
        ])
        .env(CHILD, directory.path())
        .env("HOME", directory.path())
        .env("XDG_CONFIG_HOME", directory.path())
        .env("TMPDIR", directory.path())
        .env("GIT_CONFIG_GLOBAL", global)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_CONFIG_COUNT", "0")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8(output.stdout).unwrap().contains("1 passed"));
}

#[cfg(target_os = "macos")]
#[test]
fn a_failed_case_only_rename_keeps_the_name_that_was_on_disk() {
    let fixture = Fixture::new("file.txt", true);
    let repository = &fixture.repository;
    let topic = repository.revparse_single("topic").unwrap().peel_to_commit().unwrap();
    let mut root = repository.treebuilder(Some(&topic.tree().unwrap())).unwrap();
    let renamed = root.get("file.txt").unwrap().unwrap().id();
    root.remove("file.txt").unwrap();
    root.insert("FILE.txt", renamed, FileMode::Blob.into()).unwrap();
    let tree = repository.find_tree(root.write().unwrap()).unwrap();
    let signature = Signature::now("Checkout filter", "checkout@example.test").unwrap();
    repository
        .commit(Some("refs/heads/topic"), &signature, &signature, "rename", &tree, &[&topic])
        .unwrap();
    let mut config = repository.config().unwrap();
    config.set_str("filter.upper.smudge", "false").unwrap();
    config.set_bool("filter.upper.required", true).unwrap();
    let error = fixture.checkout().unwrap_err();
    assert!(matches!(error, shared_errors::Error::CheckoutFilterFailed { .. }), "{error:?}");
    let names: Vec<_> = fs::read_dir(fixture.directory.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name.eq_ignore_ascii_case("file.txt"))
        .collect();
    assert_eq!(names, ["file.txt"]);
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"base\n");
}

#[test]
fn saving_and_applying_a_stash_run_the_smudge_filter() {
    let fixture = Fixture::new("notes.txt", true);
    let mut config = fixture.repository.config().unwrap();
    config.set_str("user.name", "Checkout filter").unwrap();
    config.set_str("user.email", "checkout@example.test").unwrap();
    let file = fixture.directory.path().join("notes.txt");
    let root = fixture.directory.path().to_str().unwrap();
    fs::write(&file, b"CHANGED\n").unwrap();

    let entry = git_engine::save_stash(
        root,
        &shared_types::StashSaveRequest {
            message: None,
            include_untracked: false,
            keep_index: false,
        },
    )
    .unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"BASE\n");

    git_engine::apply_stash(
        root,
        &shared_types::StashApplyRequest { index: 0, oid: entry.oid, reinstate_index: false },
    )
    .unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"CHANGED\n");

    let entry = git_engine::save_stash(
        root,
        &shared_types::StashSaveRequest {
            message: None,
            include_untracked: false,
            keep_index: false,
        },
    )
    .unwrap();
    git_engine::pop_stash(
        root,
        &shared_types::StashPopRequest { index: 0, oid: entry.oid, reinstate_index: true },
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"CHANGED\n");
}

#[test]
fn stash_and_switch_return_runs_the_filters_both_ways() {
    let fixture = Fixture::new("notes.txt", true);
    let mut config = fixture.repository.config().unwrap();
    config.set_str("user.name", "Checkout filter").unwrap();
    config.set_str("user.email", "checkout@example.test").unwrap();
    let file = fixture.directory.path().join("notes.txt");
    let root = fixture.directory.path().to_str().unwrap();
    let head = fixture.repository.head().unwrap();
    let branch = head.shorthand().unwrap().to_owned();
    let base = head.target().unwrap().to_string();
    fs::write(&file, b"CHANGED\n").unwrap();

    let left = git_engine::switch_with_changes(
        root,
        &shared_types::SwitchWithChangesRequest {
            target: "topic".to_owned(),
            choice: shared_types::SwitchChangesChoice::StashAndReturn,
            include_untracked: false,
            expected_head_oid: Some(base),
            expected_branch: Some(branch.clone()),
        },
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"TARGET\n");

    let returned = git_engine::switch_with_changes(
        root,
        &shared_types::SwitchWithChangesRequest {
            target: branch,
            choice: shared_types::SwitchChangesChoice::Unspecified,
            include_untracked: false,
            expected_head_oid: left.checkout.head_oid,
            expected_branch: Some("topic".to_owned()),
        },
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(returned.switch_return.unwrap().status, shared_types::SwitchReturnStatus::Applied);
    assert_eq!(fs::read(&file).unwrap(), b"CHANGED\n");
}

#[test]
fn stash_save_and_apply_keep_lfs_content_tracked_and_untracked() {
    test_support::isolate_ambient_git_config();
    let (directory, repository) = test_support::repository();
    let mut config = repository.config().unwrap();
    config.set_str("user.name", "Checkout filter").unwrap();
    config.set_str("user.email", "checkout@example.test").unwrap();
    config.set_str("filter.lfs.clean", "git-lfs clean -- %f").unwrap();
    config.set_str("filter.lfs.smudge", "git-lfs smudge -- %f").unwrap();
    config.set_bool("filter.lfs.required", true).unwrap();
    let root = directory.path().to_str().unwrap();
    let tracked = directory.path().join("tracked.psd");
    let untracked = directory.path().join("untracked.psd");
    fs::write(directory.path().join(".gitattributes"), b"*.psd filter=lfs\n").unwrap();
    fs::write(&tracked, b"committed image").unwrap();
    git_engine::stage_file(root, ".gitattributes").unwrap();
    git_engine::stage_file(root, "tracked.psd").unwrap();
    test_support::commit_all(&repository, "base", None);
    let committed = repository.head().unwrap().peel_to_tree().unwrap();
    let committed = committed.get_name("tracked.psd").unwrap().id();
    assert!(repository.find_blob(committed).unwrap().content().starts_with(b"version "));
    fs::write(&tracked, b"changed image").unwrap();
    fs::write(&untracked, b"new image").unwrap();

    let entry = git_engine::save_stash(
        root,
        &shared_types::StashSaveRequest {
            message: None,
            include_untracked: true,
            keep_index: false,
        },
    )
    .unwrap();
    assert!(!untracked.exists());
    git_engine::apply_stash(
        root,
        &shared_types::StashApplyRequest { index: 0, oid: entry.oid, reinstate_index: false },
    )
    .unwrap();

    assert_eq!(fs::read(&tracked).unwrap(), b"changed image");
    assert_eq!(fs::read(&untracked).unwrap(), b"new image");
}
