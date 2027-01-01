use super::transaction;
use crate::GitEnvironmentPolicy;
use git2::{Repository, Signature};

#[test]
fn rejected_prepare_preserves_every_ref_and_releases_locks() {
    let (directory, repo) = test_support::repository();
    repo.config().unwrap().set_str("user.name", "test").unwrap();
    repo.config().unwrap().set_str("user.email", "test@example.test").unwrap();
    let signature = Signature::now("test", "test@example.test").unwrap();
    let tree = repo.find_tree(repo.treebuilder(None).unwrap().write().unwrap()).unwrap();
    let oid = repo.commit(None, &signature, &signature, "initial", &tree, &[]).unwrap();
    let names = ["refs/backup/first", "refs/backup/second"];
    for name in names {
        repo.reference(name, oid, false, "seed").unwrap();
    }
    let hook = repo.path().join("hooks/reference-transaction");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/body-shim.sh"),
        &hook,
    )
    .unwrap();
    std::fs::write(
        hook.with_file_name("reference-transaction.body"),
        "#!/bin/sh\ncat >> hook-input\nprintf '%s\\n' \"$1\" >> hook-states\nexit 1\n",
    )
    .unwrap();
    let mut transaction =
        transaction(&repo, GitEnvironmentPolicy::ScrubInherited, "test_ref_transaction").unwrap();
    for name in names {
        transaction.lock_ref(name).unwrap();
    }
    let next = repo.blob(b"changed").unwrap();
    transaction.set_target(names[0], next, Some(&signature), "update").unwrap();
    transaction.remove(names[1]).unwrap();
    let created = "refs/backup/third";
    transaction.lock_ref(created).unwrap();
    transaction.set_target(created, oid, Some(&signature), "create").unwrap();
    assert!(matches!(
        transaction.commit(),
        Err(shared_errors::Error::ReferenceTransactionHookRejected { .. })
    ));
    assert_eq!(repo.references_glob("refs/backup/*").unwrap().count(), 2);
    for name in names {
        assert_eq!(repo.refname_to_id(name).unwrap(), oid);
        assert!(!repo.path().join(format!("{name}.lock")).exists());
    }
    assert_eq!(
        std::fs::read_to_string(directory.path().join("hook-states")).unwrap(),
        "preparing\naborted\n"
    );
    let input = std::fs::read_to_string(directory.path().join("hook-input")).unwrap();
    assert_eq!(input.lines().count(), 6);
    assert!(input.contains(&format!("{oid} {next} {}\n", names[0])));
    assert!(input.contains(&format!("{oid} {} {}\n", "0".repeat(40), names[1])));
    assert!(input.contains(&format!("{} {oid} {created}\n", "0".repeat(40))));
    assert!(repo.find_reference(created).is_err());
    assert!(!repo.path().join(format!("{created}.lock")).exists());
    std::fs::remove_file(hook).unwrap();
    let live = "refs/heads/live";
    repo.reference(live, oid, false, "live seed").unwrap();
    let live_log = std::fs::read(repo.path().join(format!("logs/{live}"))).unwrap();
    super::create_branch(&repo, "born", oid, GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_eq!(
        repo.reflog("refs/heads/born").unwrap().get(0).unwrap().message(),
        Ok(Some(format!("branch: Created from {oid}").as_str()))
    );
    assert!(matches!(
        super::create_branch(&repo, "born", oid, GitEnvironmentPolicy::ScrubInherited),
        Err(shared_errors::Error::BranchMutationRefused { .. })
    ));
    repo.reference_symbolic("refs/heads/unborn", "refs/heads/not-created", false, "seed").unwrap();
    assert!(matches!(
        super::create_branch(&repo, "unborn", oid, GitEnvironmentPolicy::ScrubInherited),
        Err(shared_errors::Error::BranchMutationRefused { .. })
    ));
    assert_eq!(
        repo.find_reference("refs/heads/unborn").unwrap().symbolic_target().unwrap(),
        Some("refs/heads/not-created")
    );
    assert!(!repo.path().join("refs/heads/unborn.lock").exists());
    for packed in [false, true] {
        for (first, next) in [("feature", "feature/x"), ("feature/x", "feature")] {
            let first = format!("refs/heads/{first}");
            let next = format!("refs/heads/{next}");
            repo.reference(&first, oid, false, "old lifetime").unwrap();
            assert!(!repo.reflog(&first).unwrap().is_empty());
            if packed {
                repo.refdb().unwrap().compress().unwrap();
                assert!(!repo.path().join(&first).exists());
            }
            super::delete_reference(
                &repo,
                &repo.find_reference(&first).unwrap(),
                GitEnvironmentPolicy::ScrubInherited,
            )
            .unwrap();
            assert!(!repo.path().join(format!("logs/{first}")).exists());
            assert!(!repo.path().join(format!("{first}.lock")).exists());
            repo.reference(&next, oid, false, "new lifetime").unwrap();
            assert_eq!(repo.reflog(&next).unwrap().len(), 1);
            super::delete_reference(
                &repo,
                &repo.find_reference(&next).unwrap(),
                GitEnvironmentPolicy::ScrubInherited,
            )
            .unwrap();
            repo.reference(&first, oid, false, "same name new lifetime").unwrap();
            assert_eq!(repo.reflog(&first).unwrap().len(), 1);
            super::delete_reference(
                &repo,
                &repo.find_reference(&first).unwrap(),
                GitEnvironmentPolicy::ScrubInherited,
            )
            .unwrap();
            assert_eq!(std::fs::read(repo.path().join(format!("logs/{live}"))).unwrap(), live_log);
        }
    }
}

#[test]
fn ref_deletes_and_raw_transactions_cannot_bypass_writer() {
    use syn::visit::Visit;

    #[derive(Default)]
    struct Calls {
        deletes: usize,
        transactions: usize,
    }
    impl<'ast> Visit<'ast> for Calls {
        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            match call.method.to_string().as_str() {
                "delete" => self.deletes += 1,
                "transaction" => self.transactions += 1,
                _ => {}
            }
            syn::visit::visit_expr_method_call(self, call);
        }
    }
    let mut directories = vec![std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src")];
    let mut files = 0;
    let mut writer_transactions = 0;
    let mut total = Calls::default();
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                directories.push(path);
                continue;
            }
            if path.extension().is_none_or(|extension| extension != "rs") {
                continue;
            }
            files += 1;
            let source = syn::parse_file(&std::fs::read_to_string(&path).unwrap()).unwrap();
            let mut calls = Calls::default();
            calls.visit_file(&source);
            if path.file_name().unwrap() == "ref_transaction.rs" {
                writer_transactions += calls.transactions;
            }
            total.deletes += calls.deletes;
            total.transactions += calls.transactions;
        }
    }
    let source_root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src");
    let library =
        syn::parse_file(&std::fs::read_to_string(source_root.join("lib.rs")).unwrap()).unwrap();
    let root_modules = library
        .items
        .iter()
        .filter_map(|item| match item {
            syn::Item::Mod(module) if module.content.is_none() => Some(module.ident.to_string()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(!root_modules.is_empty());
    assert!(files > root_modules.len(), "every declared root module plus lib.rs must be scanned");
    assert_eq!(writer_transactions, 1);
    assert_eq!(total.transactions, writer_transactions);
    assert_eq!(total.deletes, 0);
}

#[test]
fn bare_relative_hook_lookup_shares_execution_access_check() {
    use std::os::unix::fs::PermissionsExt;
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init_bare(directory.path()).unwrap();
    repo.config().unwrap().set_str("core.hooksPath", "relative-hooks").unwrap();
    let hooks = repo.path().join("relative-hooks");
    std::fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("reference-transaction");
    std::os::unix::fs::symlink(
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/body-shim.sh"),
        &hook,
    )
    .unwrap();
    std::fs::write(hook.with_file_name("reference-transaction.body"), "#!/bin/sh\nexit 1\n")
        .unwrap();
    assert!(
        crate::pre_push_hook::hook_installed(
            &repo,
            GitEnvironmentPolicy::ScrubInherited,
            "reference-transaction"
        )
        .unwrap()
    );
    let error = crate::pre_push_hook::run_hook(
        &repo,
        GitEnvironmentPolicy::ScrubInherited,
        "reference-transaction",
        &["prepared"],
        "",
        false,
        |stderr| shared_errors::Error::ReferenceTransactionHookRejected { stderr },
    )
    .unwrap_err();
    assert!(matches!(error, shared_errors::Error::ReferenceTransactionHookRejected { .. }));
    std::fs::remove_file(&hook).unwrap();
    std::fs::write(&hook, "exit 1").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(
        !crate::pre_push_hook::hook_installed(
            &repo,
            GitEnvironmentPolicy::ScrubInherited,
            "reference-transaction"
        )
        .unwrap()
    );
}

#[test]
fn hook_that_never_reads_a_large_input_stops_at_the_limit_and_output_stays_bounded() {
    let (_directory, repo) = test_support::repository();
    let hook = repo.path().join("hooks/reference-transaction");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(
        concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/body-shim.sh"),
        &hook,
    )
    .unwrap();
    let input = "x".repeat(1024 * 1024);
    let run = |body: &str, limit| {
        std::fs::write(hook.with_file_name("reference-transaction.body"), body).unwrap();
        crate::with_process_limit(limit, || {
            crate::pre_push_hook::run_hook(
                &repo,
                GitEnvironmentPolicy::ScrubInherited,
                "reference-transaction",
                &["prepared"],
                &input,
                false,
                |stderr| shared_errors::Error::ReferenceTransactionHookRejected { stderr },
            )
        })
        .unwrap_err()
    };
    assert!(matches!(
        run("sleep 600\n", Some(std::time::Duration::from_millis(200))),
        shared_errors::Error::OperationTimedOut { .. }
    ));
    let shared_errors::Error::ReferenceTransactionHookRejected { stderr } = run(
        "echo first >&2\nhead -c 1000000 /dev/zero | tr '\\0' y >&2\necho last >&2\nexit 1\n",
        None,
    ) else {
        panic!("the hook result is a rejection");
    };
    assert!(stderr.starts_with("first") && stderr.ends_with("last") && stderr.len() < 4096);
}

#[test]
fn checked_out_refusal_names_the_checkout_or_the_bare_repository() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().canonicalize().unwrap();
    let mut cases = 0;
    for bare in [false, true] {
        let main = base.join(if bare { "bare" } else { "main" });
        let repo =
            if bare { Repository::init_bare(&main) } else { Repository::init(&main) }.unwrap();
        repo.set_head("refs/heads/trunk").unwrap();
        let signature = Signature::now("test", "test@example.test").unwrap();
        let tree = repo.find_tree(repo.treebuilder(None).unwrap().write().unwrap()).unwrap();
        let oid = repo.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[]).unwrap();
        repo.branch("linked", &repo.find_commit(oid).unwrap(), false).unwrap();
        let checkout = base.join(format!("linked-{bare}"));
        let reference = repo.find_reference("refs/heads/linked").unwrap();
        repo.worktree(
            "linked",
            &checkout,
            Some(git2::WorktreeAddOptions::new().reference(Some(&reference))),
        )
        .unwrap();
        let refused = |name: &str| {
            let branch = repo.find_branch(name, git2::BranchType::Local).unwrap();
            match super::delete_branch(&repo, &branch, GitEnvironmentPolicy::ScrubInherited) {
                Ok(()) => None,
                Err(shared_errors::Error::WorktreeBranchCheckedOut {
                    branch_name,
                    worktree_path,
                }) => {
                    assert_eq!(branch_name, name);
                    Some(std::path::PathBuf::from(worktree_path).canonicalize().unwrap())
                }
                Err(error) => panic!("{error:?}"),
            }
        };
        assert_eq!(refused("linked"), Some(checkout));
        assert_eq!(refused("trunk"), Some(main));
        assert!(repo.find_reference("refs/heads/trunk").is_ok());
        cases += 1;
    }
    assert_eq!(cases, 2);
}

#[test]
fn a_branch_held_by_a_rebase_or_bisect_in_a_linked_worktree_is_not_deleted() {
    let root = tempfile::tempdir().unwrap();
    let base = root.path().canonicalize().unwrap();
    let repo = Repository::init(base.join("main")).unwrap();
    let signature = Signature::now("test", "test@example.test").unwrap();
    let tree = repo.find_tree(repo.treebuilder(None).unwrap().write().unwrap()).unwrap();
    let oid = repo.commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[]).unwrap();
    repo.branch("held", &repo.find_commit(oid).unwrap(), false).unwrap();
    let checkout = base.join("linked");
    repo.worktree("linked", &checkout, None).unwrap();
    Repository::open(&checkout).unwrap().set_head_detached(oid).unwrap();
    let admin = repo.path().join("worktrees/linked");
    let delete = || {
        let branch = repo.find_branch("held", git2::BranchType::Local).unwrap();
        super::delete_branch(&repo, &branch, GitEnvironmentPolicy::ScrubInherited)
    };
    for (file, content) in [
        ("rebase-merge/head-name", "refs/heads/held\n"),
        ("rebase-apply/head-name", "refs/heads/held\n"),
        ("rebase-merge/update-refs", "refs/heads/other\n0\n0\nrefs/heads/held\n0\n0\n"),
        ("BISECT_START", "held\n"),
    ] {
        let state = admin.join(file);
        std::fs::create_dir_all(state.parent().unwrap()).unwrap();
        std::fs::write(&state, content).unwrap();
        assert!(
            matches!(
                delete(),
                Err(shared_errors::Error::WorktreeBranchCheckedOut { worktree_path, .. })
                    if std::path::Path::new(&worktree_path) == checkout
            ),
            "{file}"
        );
        std::fs::remove_file(&state).unwrap();
    }
    for path in ["rebase-merge/head-name", "rebase-apply/head-name", "BISECT_START"] {
        let state = admin.join(path);
        std::fs::create_dir_all(state.parent().unwrap()).unwrap();
        std::fs::write(&state, b"unrelated-\xff\n").unwrap();
        super::refuse_checked_out_branch(&repo, "held").unwrap();
        std::fs::remove_file(state).unwrap();
    }
    let state = admin.join("rebase-merge/update-refs");
    let mut large = b"refs/heads/unrelated\n0\n0\n".repeat(4096);
    assert!(large.len() > 64 * 1024);
    std::fs::write(&state, &large).unwrap();
    super::refuse_checked_out_branch(&repo, "held").unwrap();
    large.extend_from_slice(b"refs/heads/held\n0\n0\n");
    std::fs::write(&state, large).unwrap();
    assert!(matches!(delete(), Err(shared_errors::Error::WorktreeBranchCheckedOut { .. })));
    std::fs::remove_file(state).unwrap();
    repo.refdb().unwrap().compress().unwrap();
    assert!(!repo.path().join("refs/heads/held").exists());
    let head = admin.join("HEAD");
    let original_head = std::fs::read(&head).unwrap();
    std::fs::remove_file(&head).unwrap();
    std::os::unix::fs::symlink("refs/heads/held", &head).unwrap();
    assert_eq!(std::fs::read(&head).unwrap_err().kind(), std::io::ErrorKind::NotFound);
    assert!(matches!(delete(), Err(shared_errors::Error::WorktreeBranchCheckedOut { .. })));
    std::fs::remove_file(&head).unwrap();
    std::fs::write(head, original_head).unwrap();
    delete().unwrap();
    assert!(repo.find_branch("held", git2::BranchType::Local).is_err());
}
