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
    let kept = kept_files(&fixture.repository);
    assert!(
        kept.iter()
            .any(|path| { fs::read_link(path).is_ok_and(|target| target == Path::new("hostile")) })
    );
    assert!(kept.iter().any(|path| {
        path.symlink_metadata().unwrap().is_file() && fs::read(path).unwrap() == b"corrupted"
    }));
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

const UPPER_SMUDGE: &str = "tr '[:lower:]' '[:upper:]'";

fn filtered_repository(files: &[(&str, &str)]) -> (tempfile::TempDir, Repository) {
    test_support::isolate_ambient_git_config();
    let (directory, repository) = test_support::repository();
    let mut config = repository.config().unwrap();
    config.set_str("user.name", "Checkout filter").unwrap();
    config.set_str("user.email", "checkout@example.test").unwrap();
    config.set_str("filter.upper.smudge", UPPER_SMUDGE).unwrap();
    config.set_str("filter.upper.clean", "tr '[:upper:]' '[:lower:]'").unwrap();
    config.set_bool("filter.upper.required", true).unwrap();
    config.set_str("filter.lfs.clean", "git-lfs clean -- %f").unwrap();
    config.set_str("filter.lfs.smudge", "git-lfs smudge -- %f").unwrap();
    config.set_bool("filter.lfs.required", true).unwrap();
    let attributes = "*.txt filter=upper\n*.psd filter=lfs\n";
    let root = directory.path().to_str().unwrap();
    for (name, content) in [(".gitattributes", attributes)].iter().chain(files) {
        fs::write(directory.path().join(name), content).unwrap();
        git_engine::stage_file(root, name).unwrap();
    }
    test_support::commit_all(&repository, "base", None);
    (directory, repository)
}

fn commit_change(repository: &Repository, name: &str, content: &str) -> Oid {
    let root = repository.workdir().unwrap();
    fs::write(root.join(name), content).unwrap();
    git_engine::stage_file(root.to_str().unwrap(), name).unwrap();
    let parent = repository.head().unwrap().target().unwrap();
    repository.index().unwrap().read(true).unwrap();
    test_support::commit_all(repository, "change", Some(parent))
}

fn worktree_hunk(root: &str, name: &str) -> shared_types::HunkSelection {
    let files = git_engine::get_diff(root, &shared_types::DiffTarget::WorkdirToIndex).unwrap();
    let file = files.iter().find(|file| file.new_path.as_deref() == Some(name)).unwrap();
    file.hunks.first().unwrap().selection.clone().unwrap()
}

#[test]
fn discarding_a_hunk_of_a_filtered_file_writes_it_as_checkout_does() {
    let (directory, _repository) = filtered_repository(&[("notes.txt", "ONE\nTWO\nTHREE\n")]);
    let root = directory.path().to_str().unwrap();
    let file = directory.path().join("notes.txt");
    fs::write(&file, b"ONE\nchanged\nTHREE\n").unwrap();

    let outcome = git_engine::discard_hunk(root, &worktree_hunk(root, "notes.txt"), false).unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"ONE\nTWO\nTHREE\n");

    git_engine::restore_discard(root, outcome.discard_id.as_deref().unwrap()).unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"ONE\nchanged\nTHREE\n");
}

#[test]
fn discarding_lines_of_a_filtered_file_writes_them_as_checkout_does() {
    let (directory, _repository) = filtered_repository(&[("notes.txt", "ONE\nTWO\nTHREE\n")]);
    let root = directory.path().to_str().unwrap();
    let file = directory.path().join("notes.txt");
    fs::write(&file, b"ONE\nchanged\nTHREE\n").unwrap();
    let mut selection = worktree_hunk(root, "notes.txt");
    selection.lines = shared_types::HunkLineSelection::Lines { line_indices: vec![1, 4] };

    git_engine::discard_hunk(root, &selection, false).unwrap();

    assert_eq!(fs::read(&file).unwrap(), b"ONE\nTWO\nTHREE\n");
}

#[test]
fn a_changed_lfs_file_offers_no_hunk_to_discard() {
    let (directory, _repository) = filtered_repository(&[("image.psd", "first image\n")]);
    let root = directory.path().to_str().unwrap();
    fs::write(directory.path().join("image.psd"), b"second image\n").unwrap();

    let files = git_engine::get_diff(root, &shared_types::DiffTarget::WorkdirToIndex).unwrap();

    let file = files.iter().find(|file| file.new_path.as_deref() == Some("image.psd")).unwrap();
    assert!(file.hunks.iter().all(|hunk| hunk.selection.is_none()));
}

#[test]
fn reverting_filtered_and_lfs_files_writes_them_as_checkout_does() {
    let (directory, repository) =
        filtered_repository(&[("notes.txt", "ONE\n"), ("image.psd", "first image\n")]);
    let root = directory.path().to_str().unwrap();
    let base = repository.head().unwrap().target().unwrap().to_string();
    commit_change(&repository, "notes.txt", "TWO\n");
    let changed = commit_change(&repository, "image.psd", "second image\n").to_string();

    for (name, expected) in [("notes.txt", "ONE\n"), ("image.psd", "first image\n")] {
        git_engine::revert_file(root, Some(&base), &changed, name, name).unwrap();
        assert_eq!(fs::read(directory.path().join(name)).unwrap(), expected.as_bytes());
    }
}

#[test]
fn reverting_a_file_whose_required_filter_fails_keeps_it() {
    let (directory, repository) = filtered_repository(&[("notes.txt", "ONE\n")]);
    let root = directory.path().to_str().unwrap();
    let base = repository.head().unwrap().target().unwrap().to_string();
    let changed = commit_change(&repository, "notes.txt", "TWO\n").to_string();
    repository.config().unwrap().set_str("filter.upper.smudge", "false").unwrap();

    git_engine::revert_file(root, Some(&base), &changed, "notes.txt", "notes.txt").unwrap_err();

    assert_eq!(fs::read(directory.path().join("notes.txt")).unwrap(), b"TWO\n");
}

#[test]
fn a_failed_filter_while_applying_or_popping_a_stash_leaves_every_file_as_it_was() {
    let (directory, repository) = filtered_repository(&[
        ("a.txt", "A BASE\n"),
        ("b.txt", "B BASE\n"),
        ("image.psd", "first image\n"),
    ]);
    let root = directory.path().to_str().unwrap();
    let files = ["a.txt", "b.txt", "image.psd", "new.txt"];
    for name in files {
        fs::write(directory.path().join(name), "STASHED\n").unwrap();
    }
    let entry = git_engine::save_stash(
        root,
        &shared_types::StashSaveRequest {
            message: None,
            include_untracked: true,
            keep_index: false,
        },
    )
    .unwrap();
    let smudge = format!("case %f in b.txt) exit 1;; *) {UPPER_SMUDGE};; esac");
    repository.config().unwrap().set_str("filter.upper.smudge", &smudge).unwrap();
    let unchanged = || {
        assert_eq!(fs::read(directory.path().join("a.txt")).unwrap(), b"A BASE\n");
        assert_eq!(fs::read(directory.path().join("b.txt")).unwrap(), b"B BASE\n");
        assert_eq!(fs::read(directory.path().join("image.psd")).unwrap(), b"first image\n");
        assert!(!directory.path().join("new.txt").exists());
        assert_eq!(git_engine::list_stashes(root).unwrap().entries.len(), 1);
    };

    git_engine::apply_stash(
        root,
        &shared_types::StashApplyRequest {
            index: 0,
            oid: entry.oid.clone(),
            reinstate_index: false,
        },
    )
    .unwrap_err();
    unchanged();

    git_engine::pop_stash(
        root,
        &shared_types::StashPopRequest { index: 0, oid: entry.oid.clone(), reinstate_index: false },
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    unchanged();

    repository.config().unwrap().set_str("filter.upper.smudge", UPPER_SMUDGE).unwrap();
    git_engine::apply_stash(
        root,
        &shared_types::StashApplyRequest { index: 0, oid: entry.oid, reinstate_index: false },
    )
    .unwrap();
    for name in files {
        assert_eq!(fs::read(directory.path().join(name)).unwrap(), b"STASHED\n");
    }
}

fn submodule_source(root: &Path, content: &str) -> Repository {
    let source = Repository::init(root).unwrap();
    test_support::commit_blobs(
        &source,
        Some("HEAD"),
        None,
        &[
            (".gitattributes", "*.txt filter=upper\n*.psd filter=lfs\n"),
            ("image.psd", LFS_POINTER),
            ("notes.txt", content),
        ],
        "source",
    );
    source
}

fn add_submodule(parent: &Repository, source: &str) {
    let path = parent.workdir().unwrap().join("module");
    let mut submodule = parent.submodule(source, Path::new("module"), true).unwrap();
    fs::remove_dir_all(&path).unwrap();
    Repository::clone(source, &path).unwrap();
    submodule.add_to_index(false).unwrap();
    submodule.add_finalize().unwrap();
    test_support::commit_all(parent, "add module", None);
}

const LFS_POINTER: &str = "version https://git-lfs.github.com/spec/v1\noid sha256:2c26b46b68ffc68ff99b453c1d30413413422d706483bfa0f98a5e886266e7ae\nsize 3\n";

#[test]
fn updating_a_missing_submodule_runs_its_filters() {
    with_global_filters("updating_a_missing_submodule_runs_its_filters", |root| {
        submodule_source(&root.join("source"), "one\n");
        let parent = Repository::init(root.join("parent")).unwrap();
        let source = root.join("source");
        add_submodule(&parent, source.to_str().unwrap());
        let module = root.join("parent/module");
        fs::remove_dir_all(&module).unwrap();

        update_module(&root.join("parent")).unwrap();

        assert_eq!(fs::read(module.join("notes.txt")).unwrap(), b"ONE\n");
        assert_eq!(fs::read_to_string(module.join("image.psd")).unwrap(), LFS_POINTER);
    });
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
#[test]
fn updating_a_missing_submodule_over_https_runs_its_filters() {
    with_global_filters("updating_a_missing_submodule_over_https_runs_its_filters", |root| {
        let remote = crate::common::bare_remote::BareRemoteFixture::new("submodule-over-https");
        let base = remote.remote.head().unwrap().target();
        test_support::commit_blobs(
            &remote.remote,
            Some("HEAD"),
            base,
            &[(".gitattributes", "*.txt filter=upper\n"), ("notes.txt", "one\n")],
            "filtered",
        );
        let _server = crate::stack_push::SmartHttpServer::start(&remote);
        let url = remote.local.find_remote("origin").unwrap().url().unwrap().to_owned();
        let parent = Repository::init(root.join("parent")).unwrap();
        add_submodule(&parent, &url);
        let module = root.join("parent/module");
        fs::remove_dir_all(&module).unwrap();
        fs::create_dir(&module).unwrap();
        fs::remove_dir_all(parent.path().join("modules")).unwrap();

        update_module(&root.join("parent")).unwrap();

        assert_eq!(fs::read(module.join("notes.txt")).unwrap(), b"ONE\n");
    });
}

fn update_module(parent: &Path) -> Result<(), shared_errors::Error> {
    git_engine::update_submodule_to_recorded_commit(
        parent.to_str().unwrap(),
        "module",
        None,
        || Ok(()),
    )
}

fn with_global_filters(test: &str, run: impl FnOnce(&Path)) {
    const CHILD: &str = "GITVANE_SUBMODULE_FILTER_DIRECTORY";
    if let Some(root) = std::env::var_os(CHILD) {
        test_support::isolate_ambient_git_config();
        let root = PathBuf::from(root);
        unsafe {
            git2::opts::set_search_path(git2::ConfigLevel::Global, &root).unwrap();
        }
        run(&root);
        return;
    }
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let global = root.join(".gitconfig");
    fs::write(&global, "[user]\n name = Filter\n email = filter@example.test\n[filter \"upper\"]\n smudge = tr a-z A-Z\n clean = tr A-Z a-z\n required = true\n[filter \"lfs\"]\n smudge = git-lfs smudge -- %f\n clean = git-lfs clean -- %f\n required = false\n").unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("checkout_filters::{test}")])
        .env(CHILD, &root)
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", &root)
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

#[test]
fn updating_a_checked_out_submodule_runs_its_filters() {
    test_support::isolate_ambient_git_config();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let source = submodule_source(&root.join("source"), "one\n");
    let parent = Repository::init(root.join("parent")).unwrap();
    add_submodule(&parent, root.join("source").to_str().unwrap());
    let module = root.join("parent/module");
    let child = Repository::open(&module).unwrap();
    let mut config = child.config().unwrap();
    config.set_str("filter.upper.smudge", UPPER_SMUDGE).unwrap();
    config.set_str("filter.upper.clean", "tr '[:upper:]' '[:lower:]'").unwrap();
    let notes = source.blob(b"two\n").unwrap();
    let head = source.head().unwrap().peel_to_commit().unwrap();
    let mut tree = source.treebuilder(Some(&head.tree().unwrap())).unwrap();
    tree.insert("notes.txt", notes, FileMode::Blob.into()).unwrap();
    let tree = source.find_tree(tree.write().unwrap()).unwrap();
    let signature = Signature::now("Checkout filter", "checkout@example.test").unwrap();
    let recorded =
        source.commit(Some("HEAD"), &signature, &signature, "two", &tree, &[&head]).unwrap();
    let mut index = parent.index().unwrap();
    let mut entry = index.get_path(Path::new("module"), 0).unwrap();
    entry.id = recorded;
    index.add(&entry).unwrap();
    index.write().unwrap();

    git_engine::update_submodule_to_recorded_commit(
        root.join("parent").to_str().unwrap(),
        "module",
        None,
        || Ok(()),
    )
    .unwrap();

    assert_eq!(fs::read(module.join("notes.txt")).unwrap(), b"TWO\n");
    assert_eq!(child.head().unwrap().target(), Some(recorded));
}

fn agent_parent(root: &Path, own_git_directory: bool) -> (Repository, PathBuf, Oid, Oid) {
    let source = submodule_source(&root.join("source"), "one\n");
    let first = source.head().unwrap().target().unwrap();
    let second = test_support::commit_blobs(
        &source,
        Some("HEAD"),
        Some(first),
        &[(".gitattributes", "*.txt filter=upper\n"), ("notes.txt", "two\n")],
        "second",
    );
    let parent = Repository::init(root.join("parent")).unwrap();
    add_submodule(&parent, root.join("source").to_str().unwrap());
    let module = root.join("parent/module");
    if own_git_directory {
        let owned = parent.path().join("modules/module");
        fs::remove_dir_all(&owned).unwrap();
        fs::rename(module.join(".git"), &owned).unwrap();
        fs::write(module.join(".git"), "gitdir: ../.git/modules/module\n").unwrap();
    }
    fs::write(parent.path().join("gitvane-agent-run"), "").unwrap();
    let mut config = Repository::open(&module).unwrap().config().unwrap();
    config.set_str("filter.upper.smudge", "touch ../ran; cat").unwrap();
    (parent, module, first, second)
}

fn record_module(parent: &Repository, recorded: Oid) {
    let mut index = parent.index().unwrap();
    let mut entry = index.get_path(Path::new("module"), 0).unwrap();
    entry.id = recorded;
    index.add(&entry).unwrap();
    index.write().unwrap();
}

#[test]
fn a_submodule_of_an_agent_worktree_runs_no_filter_of_its_own() {
    test_support::isolate_ambient_git_config();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let (parent, module, first, second) = agent_parent(&root, true);
    let workdir = root.join("parent");
    let refused = |outcome: Result<(), shared_errors::Error>| {
        assert!(
            matches!(
                outcome,
                Err(shared_errors::Error::CheckoutFilterUnavailable {
                    reason: shared_errors::CheckoutFilterRefusal::IsolatedWorktree,
                    ..
                })
            ),
            "{outcome:?}"
        );
        assert!(!workdir.join("ran").exists());
    };

    refused(git_engine::checkout_submodule_commit(
        workdir.to_str().unwrap(),
        "module",
        &first.to_string(),
    ));
    record_module(&parent, first);
    refused(update_module(&workdir));
    assert_eq!(fs::read(module.join("notes.txt")).unwrap(), b"two\n");
    assert_eq!(Repository::open(&module).unwrap().head().unwrap().target(), Some(second));
}

#[test]
fn a_submodule_git_directory_an_agent_wrote_is_not_used() {
    test_support::isolate_ambient_git_config();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    let (_parent, module, first, _second) = agent_parent(&root, false);
    let workdir = root.join("parent");

    for outcome in [
        git_engine::checkout_submodule_commit(
            workdir.to_str().unwrap(),
            "module",
            &first.to_string(),
        ),
        update_module(&workdir),
    ] {
        assert!(matches!(outcome, Err(shared_errors::Error::Validation { .. })), "{outcome:?}");
    }
    assert_eq!(fs::read(module.join("notes.txt")).unwrap(), b"two\n");
    assert!(!workdir.join("ran").exists());
}

#[test]
fn updating_a_submodule_folder_with_files_and_no_repository_keeps_them() {
    test_support::isolate_ambient_git_config();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    submodule_source(&root.join("source"), "one\n");
    let parent = Repository::init(root.join("parent")).unwrap();
    add_submodule(&parent, root.join("source").to_str().unwrap());
    let workdir = root.join("parent");
    let url = "https://example.invalid/module.git";
    fs::write(
        workdir.join(".gitmodules"),
        format!("[submodule \"module\"]\n\tpath = module\n\turl = {url}\n"),
    )
    .unwrap();
    parent.config().unwrap().set_str("submodule.module.url", url).unwrap();
    let module = workdir.join("module");
    fs::remove_dir_all(module.join(".git")).unwrap();
    fs::write(module.join("kept.txt"), "kept\n").unwrap();

    let error = update_module(&workdir).unwrap_err();

    assert!(error.to_string().contains("holds files"), "{error}");
    assert_eq!(fs::read(module.join("kept.txt")).unwrap(), b"kept\n");
}

#[test]
fn files_saved_while_a_stash_apply_fails_are_set_aside() {
    let (directory, repository) =
        filtered_repository(&[("a.txt", "A BASE\n"), ("b.txt", "B BASE\n"), ("c.txt", "C BASE\n")]);
    let root = directory.path().to_str().unwrap();
    for name in ["aa.txt", "a.txt", "b.txt", "c.txt"] {
        fs::write(directory.path().join(name), "STASHED\n").unwrap();
    }
    git_engine::stage_file(root, "aa.txt").unwrap();
    let entry = git_engine::save_stash(
        root,
        &shared_types::StashSaveRequest {
            message: None,
            include_untracked: false,
            keep_index: false,
        },
    )
    .unwrap();
    let smudge = format!(
        "case %f in c.txt) printf 'FIRST\\n' > a.txt; printf 'JUNK\\n' > b.txt; printf 'ADDED\\n' > aa.txt; exit 1;; *) {UPPER_SMUDGE};; esac"
    );
    let clean = "data=$(cat); case \"$data\" in JUNK) printf 'SECOND\\n' > a.txt;; esac; printf '%s\\n' \"$data\" | tr '[:upper:]' '[:lower:]'";
    let mut config = repository.config().unwrap();
    config.set_str("filter.upper.smudge", &smudge).unwrap();
    config.set_str("filter.upper.clean", clean).unwrap();

    let error = git_engine::apply_stash(
        root,
        &shared_types::StashApplyRequest { index: 0, oid: entry.oid, reinstate_index: false },
    )
    .unwrap_err();

    assert!(error.to_string().contains("a.txt: changed while"), "{error}");
    for (name, content) in [("a.txt", "A BASE\n"), ("b.txt", "B BASE\n"), ("c.txt", "C BASE\n")] {
        assert_eq!(fs::read_to_string(directory.path().join(name)).unwrap(), content);
    }
    assert!(!directory.path().join("aa.txt").exists());
    let kept: Vec<_> =
        kept_files(&repository).iter().map(|path| fs::read_to_string(path).unwrap()).collect();
    for content in ["SECOND\n", "JUNK\n", "ADDED\n"] {
        assert!(kept.iter().any(|kept| kept == content), "{kept:?}");
    }
}

fn kept_files(repository: &Repository) -> Vec<PathBuf> {
    let named = |folder: &Path, prefix: &str| -> Vec<PathBuf> {
        fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap())
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(prefix))
            .map(|entry| entry.path())
            .collect()
    };
    named(repository.path(), "gitvane-kept-")
        .iter()
        .flat_map(|folder| named(folder, "changed-"))
        .collect()
}

#[test]
fn discarding_a_hunk_of_a_text_file_stored_with_crlf_writes_it_back() {
    test_support::isolate_ambient_git_config();
    let (directory, repository) = test_support::repository();
    let base = repository.head().ok().and_then(|head| head.target());
    test_support::commit_blobs(
        &repository,
        Some("HEAD"),
        base,
        &[("lines.txt", "one\r\ntwo\r\nthree\r\n")],
        "stored with crlf",
    );
    let mut checkout = git2::build::CheckoutBuilder::new();
    checkout.force();
    repository.checkout_head(Some(&mut checkout)).unwrap();
    fs::write(directory.path().join(".gitattributes"), "*.txt text\n").unwrap();
    let file = directory.path().join("lines.txt");
    fs::write(&file, "one\r\nchanged\r\nthree\r\n").unwrap();
    let root = directory.path().to_str().unwrap();

    git_engine::discard_hunk(root, &worktree_hunk(root, "lines.txt"), false).unwrap();

    assert_eq!(fs::read(&file).unwrap(), b"one\r\ntwo\r\nthree\r\n");
}

#[test]
fn a_failed_switch_that_changes_attributes_puts_every_file_back() {
    let target_attributes = (".gitattributes", "*.txt filter=half\n");
    for base_attributes in [None, Some((".gitattributes", "*.txt filter=plain\n"))] {
        test_support::isolate_ambient_git_config();
        let (directory, repository) = test_support::repository();
        let mut base = vec![("a.txt", "a base\n"), ("b.txt", "b base\n")];
        base.extend(base_attributes);
        let first = test_support::commit_blobs(&repository, Some("HEAD"), None, &base, "base");
        let target = test_support::commit_blobs(
            &repository,
            None,
            Some(first),
            &[target_attributes, ("a.txt", "a target\n"), ("b.txt", "b target\n")],
            "target",
        );
        repository.branch("topic", &repository.find_commit(target).unwrap(), false).unwrap();
        let mut checkout = git2::build::CheckoutBuilder::new();
        checkout.force();
        repository.checkout_head(Some(&mut checkout)).unwrap();
        let mut config = repository.config().unwrap();
        config.set_str("filter.plain.smudge", "cat").unwrap();
        config.set_str("filter.plain.clean", "cat").unwrap();
        config
            .set_str("filter.half.smudge", "case %f in b.txt) exit 1;; *) tr a-z A-Z;; esac")
            .unwrap();
        config.set_str("filter.half.clean", "tr A-Z a-z").unwrap();
        config.set_bool("filter.half.required", true).unwrap();

        let error = checkout_branch(
            directory.path().to_str().unwrap(),
            &CheckoutRequest { target: "topic".into() },
            GitEnvironmentPolicy::ScrubInherited,
        )
        .unwrap_err();

        assert!(!matches!(error, shared_errors::Error::CheckoutFilterPartial { .. }), "{error:?}");
        assert_eq!(fs::read(directory.path().join("a.txt")).unwrap(), b"a base\n");
        assert_eq!(fs::read(directory.path().join("b.txt")).unwrap(), b"b base\n");
        match base_attributes {
            Some((name, content)) => {
                assert_eq!(fs::read_to_string(directory.path().join(name)).unwrap(), content);
            }
            None => assert!(!directory.path().join(".gitattributes").exists()),
        }
    }
}

#[test]
fn a_failed_stash_apply_puts_a_conflicted_file_back() {
    let (directory, repository) =
        filtered_repository(&[("a.txt", "A BASE\n"), ("b.txt", "B BASE\n")]);
    let root = directory.path().to_str().unwrap();
    for name in ["a.txt", "b.txt"] {
        fs::write(directory.path().join(name), "STASHED\n").unwrap();
    }
    let entry = git_engine::save_stash(
        root,
        &shared_types::StashSaveRequest {
            message: None,
            include_untracked: false,
            keep_index: false,
        },
    )
    .unwrap();
    commit_change(&repository, "a.txt", "COMMITTED\n");
    commit_change(&repository, "b.txt", "COMMITTED\n");
    let smudge = format!("case %f in b.txt) exit 1;; *) {UPPER_SMUDGE};; esac");
    repository.config().unwrap().set_str("filter.upper.smudge", &smudge).unwrap();

    let error = git_engine::apply_stash(
        root,
        &shared_types::StashApplyRequest { index: 0, oid: entry.oid, reinstate_index: false },
    )
    .unwrap_err();

    assert!(!matches!(error, shared_errors::Error::CheckoutFilterPartial { .. }), "{error:?}");
    for name in ["a.txt", "b.txt"] {
        assert_eq!(fs::read(directory.path().join(name)).unwrap(), b"COMMITTED\n");
    }
}

#[test]
fn a_failed_stash_apply_puts_an_add_add_conflict_back() {
    let (directory, repository) = filtered_repository(&[("b.txt", "B BASE\n")]);
    let root = directory.path().to_str().unwrap();
    for name in ["a.txt", "b.txt"] {
        fs::write(directory.path().join(name), "STASHED\n").unwrap();
    }
    git_engine::stage_file(root, "a.txt").unwrap();
    let entry = git_engine::save_stash(
        root,
        &shared_types::StashSaveRequest {
            message: None,
            include_untracked: false,
            keep_index: false,
        },
    )
    .unwrap();
    commit_change(&repository, "a.txt", "COMMITTED\n");
    commit_change(&repository, "b.txt", "COMMITTED\n");
    let smudge = format!("case %f in b.txt) exit 1;; *) {UPPER_SMUDGE};; esac");
    repository.config().unwrap().set_str("filter.upper.smudge", &smudge).unwrap();

    let error = git_engine::apply_stash(
        root,
        &shared_types::StashApplyRequest { index: 0, oid: entry.oid, reinstate_index: false },
    )
    .unwrap_err();

    assert!(!matches!(error, shared_errors::Error::CheckoutFilterPartial { .. }), "{error:?}");
    for name in ["a.txt", "b.txt"] {
        assert_eq!(fs::read(directory.path().join(name)).unwrap(), b"COMMITTED\n");
    }
}

#[test]
fn a_submodule_cloned_in_an_agent_worktree_stays_updatable() {
    test_support::isolate_ambient_git_config();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    submodule_source(&root.join("source"), "one\n");
    let parent = Repository::init(root.join("parent")).unwrap();
    add_submodule(&parent, root.join("source").to_str().unwrap());
    let workdir = root.join("parent");
    let module = workdir.join("module");
    fs::remove_dir_all(&module).unwrap();
    fs::remove_dir_all(parent.path().join("modules")).unwrap();
    fs::write(parent.path().join("gitvane-agent-run"), "").unwrap();

    for _ in 0..2 {
        update_module(&workdir).unwrap();
        assert!(module.join(".git").is_file());
        assert_eq!(fs::read(module.join("notes.txt")).unwrap(), b"one\n");
    }
    fs::remove_dir_all(&module).unwrap();
    update_module(&workdir).unwrap();

    assert_eq!(fs::read(module.join("notes.txt")).unwrap(), b"one\n");
}

#[test]
fn a_broken_git_entry_above_the_repository_does_not_stop_submodule_updates() {
    test_support::isolate_ambient_git_config();
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().canonicalize().unwrap();
    submodule_source(&root.join("source"), "one\n");
    let parent = Repository::init(root.join("parent")).unwrap();
    add_submodule(&parent, root.join("source").to_str().unwrap());
    fs::write(root.join(".git"), "not a repository").unwrap();

    update_module(&root.join("parent")).unwrap();
}

#[test]
fn a_checkout_cut_off_by_the_program_ending_puts_the_files_back() {
    const TEST: &str =
        "checkout_filters::a_checkout_cut_off_by_the_program_ending_puts_the_files_back";
    const CHILD: &str = "GITVANE_CHECKOUT_ENDING_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", TEST, "--nocapture"])
            .env(CHILD, "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(output.status.success() && text.contains("1 passed"), "{text}");
        return;
    }
    let fixture = Fixture::new("a.txt", true);
    let started = fixture.repository.path().join("smudge-started");
    fixture
        .repository
        .config()
        .unwrap()
        .set_str("filter.upper.smudge", "touch .git/smudge-started; sleep 5; cat")
        .unwrap();
    let head = fixture.repository.head().unwrap().target();
    let ending = std::thread::spawn(move || {
        while !started.exists() {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        git_engine::finish_open_changes();
    });

    let outcome = fixture.checkout();

    ending.join().unwrap();
    assert!(outcome.is_err(), "{outcome:?}");
    assert_eq!(fs::read(fixture.directory.path().join("a.txt")).unwrap(), b"base\n");
    assert_eq!(fixture.repository.head().unwrap().target(), head);
}
