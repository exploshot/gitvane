use std::{
    fs,
    path::{Path, PathBuf},
};

use git_engine::{GitEnvironmentPolicy, checkout_branch, checkout_commit};
use git2::{FileMode, Oid, Repository, Signature};
use shared_types::CheckoutRequest;
use syn::visit::Visit;

struct Fixture {
    directory: tempfile::TempDir,
    repository: Repository,
    target: Oid,
}

impl Fixture {
    fn new(path: &str, filtered: bool) -> Self {
        Self::with_attributes(path, filtered, filtered)
    }

    fn with_attributes(path: &str, base_attributes: bool, target_attributes: bool) -> Self {
        test_support::isolate_ambient_git_config();
        let directory = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let repository = Repository::init(directory.path()).unwrap();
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
        Self { directory, repository, target }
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
    assert_eq!(
        fixture.repository.index().unwrap().get_path(Path::new("child"), 0).unwrap().id,
        second
    );
    assert_eq!(child.head().unwrap().target(), Some(first));
    assert_eq!(fs::read(child_path.join("keep")).unwrap(), b"submodule data\n");
}

#[cfg(target_os = "linux")]
#[test]
fn filtered_checkout_copies_backups_across_worktree_filesystems() {
    use std::os::unix::fs::MetadataExt;
    let fixture = Fixture::new("file.txt", true);
    let directory = tempfile::tempdir_in("/dev/shm").unwrap();
    assert_ne!(
        fs::metadata(fixture.repository.path()).unwrap().dev(),
        fs::metadata(directory.path()).unwrap().dev()
    );
    let worktree = directory.path().join("checkout");
    fixture.repository.worktree("cross-device", &worktree, None).unwrap();
    checkout_commit(
        worktree.to_str().unwrap(),
        &fixture.target.to_string(),
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(fs::read(worktree.join("file.txt")).unwrap(), b"TARGET\n");
}

#[test]
fn checkout_branch_changes_a_tracked_symlink_next_to_a_filtered_file() {
    let fixture = Fixture::new("file.txt", true);
    fixture.symlink(Some("replacement"));
    fixture.checkout().unwrap();
    assert_eq!(
        fs::read_link(fixture.directory.path().join("link")).unwrap(),
        Path::new("replacement")
    );
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"TARGET\n");
}

#[test]
fn checkout_branch_removes_a_tracked_symlink_next_to_a_filtered_file() {
    let fixture = Fixture::new("file.txt", true);
    fixture.symlink(None);
    fixture.checkout().unwrap();
    assert_eq!(
        fs::symlink_metadata(fixture.directory.path().join("link")).unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"TARGET\n");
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
fn dirty_worktree_with_many_changed_paths_gives_checkout_refused() {
    let fixture = Fixture::new("file.txt", true);
    let names = (0..1600).map(|id| format!("dirty-{id:04}-{}", "x".repeat(64))).collect::<Vec<_>>();
    let blob = fixture.repository.blob(b"clean\n").unwrap();
    let entries =
        names.iter().map(|name| (name.as_str(), Some((blob, FileMode::Blob)))).collect::<Vec<_>>();
    fixture.commit_entries("HEAD", &entries);
    let index = fixture.repository.index().unwrap();
    assert!(index.iter().map(|entry| entry.path.len() + 4).sum::<usize>() > 64 * 1024);
    for name in &names {
        fs::write(fixture.directory.path().join(name), b"dirty\n").unwrap();
    }
    let error = checkout_commit(
        fixture.path(),
        &fixture.target.to_string(),
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(error, shared_errors::Error::Git { operation: "checkout_refused", .. }));
}

#[test]
fn checkout_branch_runs_smudge() {
    let fixture = Fixture::new("file.txt", true);
    fixture.checkout().unwrap();
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"TARGET\n");
}

#[test]
fn checkout_uses_attributes_introduced_only_by_the_target_tree() {
    let fixture = Fixture::with_attributes("file.txt", false, true);
    assert!(!fixture.directory.path().join(".gitattributes").exists());
    fixture.checkout().unwrap();
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"TARGET\n");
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
fn filtered_checkout_streams_files_larger_than_diagnostic_limits() {
    let fixture = Fixture::new("file.txt", true);
    let parent = fixture.repository.find_commit(fixture.target).unwrap();
    let mut builder = fixture.repository.treebuilder(Some(&parent.tree().unwrap())).unwrap();
    let bytes = vec![b'x'; 2 * 1024 * 1024];
    builder
        .insert("file.txt", fixture.repository.blob(&bytes).unwrap(), FileMode::Blob.into())
        .unwrap();
    let tree = fixture.repository.find_tree(builder.write().unwrap()).unwrap();
    let signature = Signature::now("Checkout filter", "checkout@example.test").unwrap();
    fixture
        .repository
        .commit(Some("refs/heads/topic"), &signature, &signature, "large", &tree, &[&parent])
        .unwrap();
    fixture.checkout().unwrap();
    let actual = fs::read(fixture.directory.path().join("file.txt")).unwrap();
    assert_eq!(actual.len(), bytes.len());
    assert!(actual.iter().all(|byte| *byte == b'X'));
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
fn checkout_branch_plain_repository_keeps_native_behavior() {
    let fixture = Fixture::new("file.txt", false);
    fixture.checkout().unwrap();
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"target\n");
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
fn config_only_environment_cannot_hide_checkout_filters() {
    const CHILD: &str = "GITVANE_CHECKOUT_CONFIG_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let fixture = Fixture::new("file.txt", true);
        fixture.checkout().unwrap();
        assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"TARGET\n");
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "checkout_filters::config_only_environment_cannot_hide_checkout_filters"])
        .env(CHILD, "1")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .env("GIT_CONFIG_COUNT", "0")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG", "/dev/null")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(String::from_utf8(output.stdout).unwrap().contains("1 passed"));
}

#[test]
fn checkout_uses_process_protocol_before_smudge_and_cleans_on_the_next_checkout() {
    let fixture = Fixture::new("file.txt", true);
    let base = fixture.repository.head().unwrap().target().unwrap();
    let script = r#"import sys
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
flush()
while True:
    headers = section()
    if not headers:
        break
    content = b''.join(section())
    content = content.upper() if b'command=smudge\n' in headers else content.lower()
    send(b'status=success\n')
    flush()
    send(content)
    flush()
    flush()
"#;
    let process = format!("python3 -u -c '{}'", script.replace('\'', "'\\''"));
    let mut config = fixture.repository.config().unwrap();
    config.set_str("filter.upper.process", &process).unwrap();
    config.set_str("filter.upper.smudge", "false").unwrap();
    fixture.checkout().unwrap();
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"TARGET\n");
    checkout_commit(fixture.path(), &base.to_string(), GitEnvironmentPolicy::ScrubInherited)
        .unwrap();
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"BASE\n");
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
fn filtered_linked_worktree_checkout_materializes_like_git() {
    let fixture = Fixture::new("file.txt", true);
    let linked_path = fixture.directory.path().join("linked");
    fixture.repository.worktree("linked", &linked_path, None).unwrap();
    checkout_commit(
        linked_path.to_str().unwrap(),
        &fixture.target.to_string(),
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap();
    assert_eq!(fs::read(linked_path.join("file.txt")).unwrap(), b"TARGET\n");
}

#[derive(Default)]
struct CheckoutCalls {
    population: usize,
    unchecked: Vec<String>,
}

impl<'ast> Visit<'ast> for CheckoutCalls {
    fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
        if let syn::Expr::Path(path) = call.func.as_ref()
            && path.path.segments.iter().any(|segment| segment.ident == "Repository")
            && let Some(method) = path.path.segments.last()
            && ["checkout_tree", "checkout_index", "checkout_head"]
                .contains(&method.ident.to_string().as_str())
        {
            self.population += 1;
            self.unchecked.push(quote_path(&path.path));
        }
        syn::visit::visit_expr_call(self, call);
    }

    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        let name = call.method.to_string();
        if ["checkout_tree", "checkout_index", "checkout_head"].contains(&name.as_str()) {
            self.population += 1;
            let checked = gated_checkout_receiver(&call.receiver);
            if !checked {
                let receiver = match call.receiver.as_ref() {
                    syn::Expr::Path(path) => quote_path(&path.path),
                    _ => "expression".to_owned(),
                };
                self.unchecked.push(format!("{receiver}::{name}"));
            }
        }
        syn::visit::visit_expr_method_call(self, call);
    }
}

fn gated_checkout_receiver(expression: &syn::Expr) -> bool {
    match expression {
        syn::Expr::Try(expression) => gated_checkout_receiver(&expression.expr),
        syn::Expr::Match(expression) => gated_checkout_receiver(&expression.expr),
        syn::Expr::Call(call) => match call.func.as_ref() {
            syn::Expr::Path(path) => path
                .path
                .segments
                .last()
                .is_some_and(|part| part.ident == "require_unfiltered_checkout"),
            _ => false,
        },
        _ => false,
    }
}

fn quote_path(path: &syn::Path) -> String {
    path.segments.iter().map(|segment| segment.ident.to_string()).collect::<Vec<_>>().join("::")
}

#[test]
fn checkout_audit_detects_method_and_associated_calls() {
    let parsed = syn::parse_file("fn bypass(repo: &Repository) { repo.checkout_tree(object, None); Repository::checkout_tree(repo, object, None); }").unwrap();
    let mut calls = CheckoutCalls::default();
    calls.visit_file(&parsed);
    assert_eq!(calls.population, 2);
    assert_eq!(calls.unchecked.len(), calls.population);
}

fn rust_sources(root: &Path, paths: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_sources(&path, paths);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            paths.push(path);
        }
    }
}

#[test]
fn every_libgit2_checkout_requires_the_shared_filter_gate() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut sources = Vec::new();
    rust_sources(&root, &mut sources);
    assert!(sources.len() >= 40);
    sources.sort();
    let mut calls = CheckoutCalls::default();
    let mut offenders = Vec::new();
    for path in sources {
        if path.file_name().unwrap() == "checkout_filters.rs" {
            continue;
        }
        let parsed = syn::parse_file(&fs::read_to_string(&path).unwrap()).unwrap();
        let before = calls.unchecked.len();
        calls.visit_file(&parsed);
        if calls.unchecked.len() > before {
            offenders.push(path);
        }
    }
    assert_eq!(calls.population, 17);
    assert!(calls.unchecked.is_empty());
    assert!(offenders.is_empty());
}

#[test]
fn public_checkout_entry_points_filter_or_refuse() {
    let exported = syn::parse_file(include_str!("../src/lib.rs")).unwrap();
    fn names(tree: &syn::UseTree, found: &mut Vec<String>) {
        match tree {
            syn::UseTree::Name(name) if name.ident.to_string().starts_with("checkout_") => {
                found.push(name.ident.to_string());
            }
            syn::UseTree::Path(path) => names(&path.tree, found),
            syn::UseTree::Group(group) => {
                for item in &group.items {
                    names(item, found);
                }
            }
            _ => {}
        }
    }
    let mut population = Vec::new();
    for item in exported.items {
        if let syn::Item::Use(item) = item
            && matches!(item.vis, syn::Visibility::Public(_))
        {
            names(&item.tree, &mut population);
        }
    }
    let mut sources = Vec::new();
    rust_sources(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut sources);
    assert!(sources.len() >= 40);
    for path in sources {
        if path.file_name().unwrap() == "checkout_filters.rs" {
            continue;
        }
        let parsed = syn::parse_file(&fs::read_to_string(path).unwrap()).unwrap();
        for item in parsed.items {
            if let syn::Item::Fn(item) = item
                && matches!(item.vis, syn::Visibility::Public(_))
            {
                let mut calls = CheckoutCalls::default();
                calls.visit_block(&item.block);
                if calls.population > 0 {
                    population.push(item.sig.ident.to_string());
                }
            }
        }
    }
    population.sort();
    population.dedup();
    assert!(population.len() >= 5);
    let table = [
        "checkout_branch",
        "checkout_commit",
        "checkout_submodule_commit",
        "position_agent_worktree",
        "restore_paths",
    ];
    assert_eq!(population, table);
    for entry in table {
        let fixture = Fixture::new("file.txt", true);
        match entry {
            "checkout_branch" => {
                fixture.checkout().unwrap();
            }
            "checkout_commit" => {
                checkout_commit(
                    fixture.path(),
                    &fixture.target.to_string(),
                    GitEnvironmentPolicy::ScrubInherited,
                )
                .unwrap();
            }
            "checkout_submodule_commit" => {
                let parent_directory =
                    tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
                let parent = Repository::init(parent_directory.path()).unwrap();
                let child_path = parent_directory.path().join("child");
                let mut submodule =
                    parent.submodule(fixture.path(), Path::new("child"), true).unwrap();
                let mut options = git2::SubmoduleUpdateOptions::new();
                submodule.clone(Some(&mut options)).unwrap();
                submodule.add_finalize().unwrap();
                let child = Repository::open(&child_path).unwrap();
                child
                    .config()
                    .unwrap()
                    .set_str("filter.upper.smudge", "tr '[:lower:]' '[:upper:]'")
                    .unwrap();
                git_engine::checkout_submodule_commit(
                    parent_directory.path().to_str().unwrap(),
                    "child",
                    &fixture.target.to_string(),
                )
                .unwrap();
                assert_eq!(fs::read(child_path.join("file.txt")).unwrap(), b"TARGET\n");
                continue;
            }
            "position_agent_worktree" => {
                let identity = git_engine::create_agent_worktree(
                    fixture.path(),
                    shared_types::AgentRunId::from_bytes([11; 16]),
                    shared_types::WorktreeId::from_bytes([22; 16]),
                )
                .unwrap();
                fixture
                    .repository
                    .config()
                    .unwrap()
                    .set_str("filter.upper.smudge", "touch executed; cat")
                    .unwrap();
                let error = git_engine::position_agent_worktree(
                    fixture.path(),
                    &identity,
                    &fixture.target.to_string(),
                )
                .unwrap_err();
                assert!(matches!(error, shared_errors::Error::CheckoutFilterUnavailable { .. }));
                assert_eq!(fs::read(identity.canonical_path.join("file.txt")).unwrap(), b"base\n");
                assert!(!identity.canonical_path.join("executed").exists());
                continue;
            }
            "restore_paths" => {
                let path = fixture.directory.path().join("file.txt");
                fs::write(&path, b"edited\n").unwrap();
                let error =
                    git_engine::restore_paths(fixture.path(), &["file.txt".into()]).unwrap_err();
                assert!(matches!(error, shared_errors::Error::CheckoutFilterUnavailable { .. }));
                assert_eq!(fs::read(path).unwrap(), b"edited\n");
                continue;
            }
            _ => unreachable!(),
        }
        assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"TARGET\n");
    }
}

#[test]
fn attributes_without_a_configured_output_driver_pass_through() {
    for key in [None, Some("filter.upper.clean"), Some("filter.upper.required")] {
        let fixture = Fixture::new("file.txt", true);
        let mut config = fixture.repository.config().unwrap();
        config.remove("filter.upper.smudge").unwrap();
        config.remove("filter.upper.clean").unwrap();
        if let Some(key) = key {
            config.set_str(key, "true").unwrap();
        }
        fixture.checkout().unwrap();
        assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"target\n");
    }
}

#[test]
fn restore_only_checks_paths_being_written() {
    let fixture = Fixture::new("file.txt", true);
    fs::write(fixture.directory.path().join("plain"), b"plain\n").unwrap();
    let mut index = fixture.repository.index().unwrap();
    index.add_path(Path::new("plain")).unwrap();
    index.write().unwrap();
    fs::write(fixture.directory.path().join("plain"), b"edited\n").unwrap();
    git_engine::restore_paths(fixture.path(), &["plain".to_owned()]).unwrap();
    assert_eq!(fs::read(fixture.directory.path().join("plain")).unwrap(), b"plain\n");
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"base\n");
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
        git_engine::restore_paths(fixture.path(), &["file.txt".into()]).unwrap();
        assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"base\n");
        let base = fixture.repository.head().unwrap().target().unwrap();
        fixture.checkout().unwrap();
        assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"target\n");
        checkout_commit(fixture.path(), &base.to_string(), GitEnvironmentPolicy::ScrubInherited)
            .unwrap();
        assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"base\n");
        super::rebase_application::completed_rebase_updates_branch_index_worktree_and_removes_recovery_refs();
        super::rebase_application::completed_rebase_under_a_repository_binding_updates_the_source();
        super::conflicts::resolve_merge_conflicts_accepts_ours();
        super::stack_restack::apply_moves_every_linear_ref_and_refreshes_a_clean_checkout();
        return;
    }
    let directory = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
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

#[test]
fn unchanged_filtered_paths_do_not_change_plain_checkout() {
    const CHILD: &str = "GITVANE_UNCHANGED_FILTER_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let empty = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "checkout_filters::unchanged_filtered_paths_do_not_change_plain_checkout",
            ])
            .env(CHILD, "1")
            .env("PATH", empty.path())
            .env("HOME", empty.path())
            .env("XDG_CONFIG_HOME", empty.path())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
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
        return;
    }

    let fixture = Fixture::new("file.txt", true);
    let base = fixture.repository.head().unwrap().peel_to_commit().unwrap();
    let mut builder = fixture.repository.treebuilder(Some(&base.tree().unwrap())).unwrap();
    builder
        .insert("plain", fixture.repository.blob(b"plain\n").unwrap(), FileMode::Blob.into())
        .unwrap();
    let tree = fixture.repository.find_tree(builder.write().unwrap()).unwrap();
    let signature = Signature::now("Checkout filter", "checkout@example.test").unwrap();
    let target =
        fixture.repository.commit(None, &signature, &signature, "plain", &tree, &[&base]).unwrap();
    fixture
        .repository
        .find_reference("refs/heads/topic")
        .unwrap()
        .set_target(target, "plain")
        .unwrap();
    let mut config = fixture.repository.config().unwrap();
    config.set_str("filter.upper.smudge", "false").unwrap();
    config.set_bool("filter.upper.required", true).unwrap();
    fs::write(fixture.directory.path().join("file.txt"), b"edited\n").unwrap();
    fixture.checkout().unwrap();
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"edited\n");
    assert_eq!(fs::read(fixture.directory.path().join("plain")).unwrap(), b"plain\n");
}
