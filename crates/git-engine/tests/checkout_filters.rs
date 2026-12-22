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
    assert!(matches!(fixture.checkout(), Err(shared_errors::Error::CheckoutFilterFailed { .. })));
    index.read(true).unwrap();
    assert_eq!(index.get_path(Path::new("file.txt"), 0).unwrap().id, staged);
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"base\n");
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
    assert!(matches!(fixture.checkout(), Err(shared_errors::Error::CheckoutFilterFailed { .. })));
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
    let previous = fixture.repository.head().unwrap().target();
    let mut config = fixture.repository.config().unwrap();
    config.set_str("filter.upper.smudge", "false").unwrap();
    config.set_bool("filter.upper.required", true).unwrap();
    let error = fixture.checkout().unwrap_err();
    assert!(matches!(error, shared_errors::Error::CheckoutFilterFailed { .. }));
    assert_eq!(fixture.repository.head().unwrap().target(), previous);
    let path = fixture.directory.path().join("file.txt");
    if path.exists() {
        assert_ne!(fs::read(path).unwrap(), b"target\n");
    }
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
fn optional_filter_failure_is_also_fail_closed() {
    let fixture = Fixture::new("file.txt", true);
    fixture.repository.config().unwrap().set_str("filter.upper.smudge", "false").unwrap();
    let error = fixture.checkout().unwrap_err();
    assert!(matches!(error, shared_errors::Error::CheckoutFilterFailed { .. }));
    let path = fixture.directory.path().join("file.txt");
    if path.exists() {
        assert_ne!(fs::read(path).unwrap(), b"target\n");
    }
}

#[test]
fn filter_names_with_equals_refuse_before_passthrough_or_execution() {
    let fixture = Fixture::new("file.txt", true);
    fs::create_dir_all(fixture.directory.path().join(".git/info")).unwrap();
    fs::write(fixture.directory.path().join(".git/info/attributes"), b"*.txt filter=foo=bar\n")
        .unwrap();
    fixture
        .repository
        .config()
        .unwrap()
        .set_str("filter.foo=bar.smudge", "touch executed; false")
        .unwrap();
    let error = fixture.checkout().unwrap_err();
    assert!(matches!(
        error,
        shared_errors::Error::CheckoutFilterUnavailable {
            reason: shared_errors::CheckoutFilterRefusal::UnsupportedDriverName,
            ..
        }
    ));
    assert_eq!(fs::read(fixture.directory.path().join("file.txt")).unwrap(), b"base\n");
    assert!(!fixture.directory.path().join("executed").exists());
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
fn filtered_linked_worktree_checkout_refuses_without_executing_driver() {
    let fixture = Fixture::new("file.txt", true);
    let linked_path = fixture.directory.path().join("linked");
    fixture.repository.worktree("linked", &linked_path, None).unwrap();
    fixture
        .repository
        .config()
        .unwrap()
        .set_str("filter.upper.smudge", "touch executed; cat")
        .unwrap();
    let error = checkout_commit(
        linked_path.to_str().unwrap(),
        &fixture.target.to_string(),
        GitEnvironmentPolicy::ScrubInherited,
    )
    .unwrap_err();
    assert!(matches!(error, shared_errors::Error::CheckoutFilterUnavailable { .. }));
    assert!(!linked_path.join("executed").exists());
    assert!(!fixture.directory.path().join("executed").exists());
}

#[derive(Default)]
struct CheckoutCalls {
    population: usize,
    unchecked: Vec<String>,
}

impl<'ast> Visit<'ast> for CheckoutCalls {
    fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
        let name = call.method.to_string();
        if ["checkout_tree", "checkout_index", "checkout_head"].contains(&name.as_str()) {
            self.population += 1;
            let checked = match call.receiver.as_ref() {
                syn::Expr::Try(checked) => match checked.expr.as_ref() {
                    syn::Expr::Call(checked) => match checked.func.as_ref() {
                        syn::Expr::Path(checked) => checked
                            .path
                            .segments
                            .last()
                            .is_some_and(|part| part.ident == "require_unfiltered_checkout"),
                        _ => false,
                    },
                    _ => false,
                },
                _ => false,
            };
            if !checked {
                self.unchecked.push(name);
            }
        }
        syn::visit::visit_expr_method_call(self, call);
    }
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
    let mut calls = CheckoutCalls::default();
    let mut offenders = Vec::new();
    for path in sources {
        let parsed = syn::parse_file(&fs::read_to_string(&path).unwrap()).unwrap();
        let before = calls.unchecked.len();
        calls.visit_file(&parsed);
        if calls.unchecked.len() > before {
            offenders.push(path);
        }
    }
    assert!(calls.population >= 18);
    assert!(offenders.is_empty(), "{offenders:?}");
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
                child.config().unwrap().set_str("filter.upper.smudge", "false").unwrap();
                let previous = fs::read(child_path.join("file.txt")).unwrap();
                let error = git_engine::checkout_submodule_commit(
                    parent_directory.path().to_str().unwrap(),
                    "child",
                    &fixture.target.to_string(),
                )
                .unwrap_err();
                assert!(matches!(error, shared_errors::Error::CheckoutFilterUnavailable { .. }));
                assert_eq!(fs::read(child_path.join("file.txt")).unwrap(), previous);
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
