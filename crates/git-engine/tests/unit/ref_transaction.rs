#![cfg(unix)]

use super::RefTransaction;
use crate::GitEnvironmentPolicy;
use git2::{Repository, Signature};

#[test]
fn rejected_prepare_preserves_every_ref_and_releases_locks() {
    let directory = tempfile::tempdir().unwrap();
    let repo = Repository::init(directory.path()).unwrap();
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
    let mut transaction = RefTransaction::new(&repo, GitEnvironmentPolicy::ScrubInherited).unwrap();
    for name in names {
        transaction.lock_ref(name).unwrap();
    }
    let next = repo.blob(b"changed").unwrap();
    transaction.set_target(names[0], next, Some(&signature), "update").unwrap();
    transaction.remove(names[1]).unwrap();
    let created = "refs/backup/third";
    transaction.lock_ref(created).unwrap();
    transaction.set_target(created, oid, Some(&signature), "create").unwrap();
    assert!(transaction.commit().is_err());
    assert_eq!(repo.references_glob("refs/backup/*").unwrap().count(), 2);
    for name in names {
        assert_eq!(repo.refname_to_id(name).unwrap(), oid);
        assert!(!repo.path().join(format!("{name}.lock")).exists());
    }
    assert_eq!(
        std::fs::read_to_string(directory.path().join("hook-states")).unwrap(),
        "prepared\naborted\n"
    );
    let input = std::fs::read_to_string(directory.path().join("hook-input")).unwrap();
    assert_eq!(input.lines().count(), 6);
    assert!(input.contains(&format!("{oid} {next} {}\n", names[0])));
    assert!(input.contains(&format!("{oid} {} {}\n", "0".repeat(40), names[1])));
    assert!(input.contains(&format!("{} {oid} {created}\n", "0".repeat(40))));
    assert!(repo.find_reference(created).is_err());
    assert!(!repo.path().join(format!("{created}.lock")).exists());
}

#[test]
fn ref_deletes_and_raw_transactions_cannot_bypass_writer() {
    use syn::visit::Visit;

    #[derive(Default)]
    struct Calls {
        deletes: usize,
        transactions: usize,
        removes: usize,
    }
    impl<'ast> Visit<'ast> for Calls {
        fn visit_expr_method_call(&mut self, call: &'ast syn::ExprMethodCall) {
            match call.method.to_string().as_str() {
                "delete" => self.deletes += 1,
                "transaction" => self.transactions += 1,
                "remove" => self.removes += 1,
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
            total.removes += calls.removes;
        }
    }
    assert!(files > 1);
    assert!(total.removes > 0);
    assert_eq!(writer_transactions, 1);
    assert_eq!(total.transactions, writer_transactions);
    assert_eq!(total.deletes, 0);
}
