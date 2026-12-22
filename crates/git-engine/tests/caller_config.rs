use std::{fs, process::Command};

use git_engine::{GitEnvironmentPolicy, get_commit_identity, list_tags};
use git2::{Repository, Signature};

mod git_environment {
    pub use git_engine::GitEnvironmentPolicy;
}

#[path = "../src/caller_config.rs"]
mod implementation;

const CHILD: &str = "GITVANE_CALLER_CONFIG_CASE";

#[test]
fn caller_overlay_matches_git() {
    let cases = [
        "old",
        "new",
        "precedence",
        "local",
        "global",
        "worktree",
        "empty-count",
        "gitdir",
        "onbranch",
        "include",
        "command-onbranch",
        "relative",
        "malformed",
        "identity",
        "config-only",
        "invalid-config-only",
        "multivalue",
        "nosystem",
        "levels",
    ];
    for case in cases {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "caller_config::overlay_child", "--nocapture"])
            .env(CHILD, case)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{case}: {}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
#[ignore = "isolated environment fixture"]
fn overlay_child() {
    let case = std::env::var(CHILD).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path();
    let repo = Repository::init(home.join("repo")).unwrap();
    repo.set_head("refs/heads/topic").unwrap();
    let system = home.join("system");
    let global = home.join("global");
    let included = home.join("included");
    fs::write(
        &system,
        "[tag]\nsort = -refname\n[user]\nname = System\nemail = system@example.test\n",
    )
    .unwrap();
    fs::write(
        &global,
        "[tag]\nsort = version:refname\n[user]\nname = Global\nemail = global@example.test\n",
    )
    .unwrap();
    fs::write(
        &included,
        "[tag]\nsort = -refname\n[user]\nname = Included\nemail = included@example.test\n",
    )
    .unwrap();
    let mut config = repo.config().unwrap();
    config.set_str("tag.sort", "refname").unwrap();
    config.set_str("user.name", "Local").unwrap();
    config.set_str("user.email", "local@example.test").unwrap();
    let tree = repo.find_tree(repo.index().unwrap().write_tree().unwrap()).unwrap();
    let signature = Signature::now("Fixture", "fixture@example.test").unwrap();
    let oid = repo.commit(Some("HEAD"), &signature, &signature, "fixture", &tree, &[]).unwrap();
    let object = repo.find_object(oid, None).unwrap();
    for name in ["v1", "v2", "v10"] {
        repo.tag_lightweight(name, &object, false).unwrap();
    }
    unsafe {
        for key in [
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_PARAMETERS",
            "GIT_CONFIG_NOSYSTEM",
            "GIT_AUTHOR_NAME",
            "GIT_AUTHOR_EMAIL",
            "GIT_AUTHOR_DATE",
            "GIT_COMMITTER_NAME",
            "GIT_COMMITTER_EMAIL",
            "GIT_COMMITTER_DATE",
            "EMAIL",
        ] {
            std::env::remove_var(key);
        }
        std::env::set_var("HOME", home);
        std::env::set_var("XDG_CONFIG_HOME", home);
        std::env::set_var("GIT_CONFIG_SYSTEM", &system);
        std::env::set_var("GIT_CONFIG_GLOBAL", &global);
        match case.as_str() {
            "old" => std::env::set_var(
                "GIT_CONFIG_PARAMETERS",
                "'tag.sort=-refname' 'user.name=O'\\''Brien Author'",
            ),
            "new" => std::env::set_var(
                "GIT_CONFIG_PARAMETERS",
                "'tag.sort'='-refname' 'user.name'='O'\\''Brien Author'",
            ),
            "precedence" | "worktree" => {
                config.set_bool("extensions.worktreeConfig", true).unwrap();
                fs::write(
                    repo.path().join("config.worktree"),
                    "[tag]\nsort = version:refname\n[user]\nname = Worktree\n",
                )
                .unwrap();
                if case == "precedence" {
                    std::env::set_var("GIT_CONFIG_COUNT", "2");
                    std::env::set_var("GIT_CONFIG_KEY_0", "tag.sort");
                    std::env::set_var("GIT_CONFIG_VALUE_0", "refname");
                    std::env::set_var("GIT_CONFIG_KEY_1", "user.name");
                    std::env::set_var("GIT_CONFIG_VALUE_1", "Count");
                    std::env::set_var(
                        "GIT_CONFIG_PARAMETERS",
                        "'tag.sort=-refname' 'user.name=Parameters'",
                    );
                }
            }
            "gitdir" | "onbranch" => {
                let condition = if case == "gitdir" {
                    format!("gitdir:{}", repo.path().display())
                } else {
                    "onbranch:topic".into()
                };
                config
                    .set_str(&format!("includeIf.{condition}.path"), included.to_str().unwrap())
                    .unwrap();
            }
            "include" => std::env::set_var(
                "GIT_CONFIG_PARAMETERS",
                format!("'include.path={}'", included.display()),
            ),
            "command-onbranch" => std::env::set_var(
                "GIT_CONFIG_PARAMETERS",
                format!("'includeIf.onbranch:topic.path={}'", included.display()),
            ),
            "local" => {}
            "global" => {
                config.remove("user.name").unwrap();
                config.remove("user.email").unwrap();
                config.remove("tag.sort").unwrap();
            }
            "empty-count" => std::env::set_var("GIT_CONFIG_COUNT", ""),
            "invalid-config-only" => {
                std::env::set_var("GIT_CONFIG_PARAMETERS", "'user.useConfigOnly=invalid'")
            }
            "relative" => std::env::set_var("GIT_CONFIG_PARAMETERS", "'include.path=relative'"),
            "malformed" => std::env::set_var("GIT_CONFIG_PARAMETERS", "'tag.sort=-refname"),
            "identity" => std::env::set_var(
                "GIT_CONFIG_PARAMETERS",
                "'author.name=Author' 'author.email=author@example.test' 'committer.name=Committer' 'committer.email=committer@example.test'",
            ),
            "multivalue" => {
                config.set_multivar("test.values", "^$", "local").unwrap();
                std::env::set_var("GIT_CONFIG_COUNT", "2");
                std::env::set_var("GIT_CONFIG_KEY_0", "test.values");
                std::env::set_var("GIT_CONFIG_VALUE_0", "count first");
                std::env::set_var("GIT_CONFIG_KEY_1", "test.values");
                std::env::set_var("GIT_CONFIG_VALUE_1", "count second");
                std::env::set_var(
                    "GIT_CONFIG_PARAMETERS",
                    "'test.values=parameter first' 'test.values'='parameter second'",
                );
            }
            "nosystem" | "levels" => {
                config.remove("user.name").unwrap();
                config.remove("user.email").unwrap();
                config.remove("tag.sort").unwrap();
                fs::write(&global, "").unwrap();
                if case == "nosystem" {
                    std::env::set_var("GIT_CONFIG_NOSYSTEM", "true");
                    std::env::set_var("GIT_AUTHOR_NAME", "Environment");
                    std::env::set_var("GIT_AUTHOR_EMAIL", "environment@example.test");
                }
            }
            "config-only" => {
                config.remove("user.name").unwrap();
                config.remove("user.email").unwrap();
                fs::write(&global, "[user]\nuseConfigOnly = true\n").unwrap();
                std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
            }
            _ => panic!("unknown case"),
        }
    }
    let before = fs::read(repo.path().join("config")).unwrap();
    let path = repo.workdir().unwrap();
    let stock = Command::new("git").current_dir(path).args(["tag", "--list"]).output().unwrap();
    let actual = list_tags(path.to_str().unwrap());
    if matches!(case.as_str(), "relative" | "malformed") {
        assert!(!stock.status.success());
        assert!(matches!(
            actual,
            Err(shared_errors::Error::Git { .. }) | Err(shared_errors::Error::Validation { .. })
        ));
        return;
    }
    assert!(stock.status.success(), "{}", String::from_utf8_lossy(&stock.stderr));
    let stock_tags: Vec<_> =
        String::from_utf8(stock.stdout).unwrap().lines().map(str::to_owned).collect();
    assert_eq!(stock_tags.len(), repo.tag_names(None).unwrap().len());
    assert!(!stock_tags.is_empty());
    assert_eq!(actual.unwrap(), stock_tags);
    let stock =
        Command::new("git").current_dir(path).args(["var", "GIT_AUTHOR_IDENT"]).output().unwrap();
    let actual = get_commit_identity(path.to_str().unwrap(), GitEnvironmentPolicy::HonourCaller);
    if matches!(case.as_str(), "config-only" | "invalid-config-only") {
        assert!(!stock.status.success());
        assert!(actual.is_err());
    } else {
        assert!(stock.status.success());
        let identity = actual.unwrap().unwrap();
        assert!(
            String::from_utf8(stock.stdout)
                .unwrap()
                .starts_with(&format!("{} <{}>", identity.name, identity.email))
        );
    }
    let overlay = implementation::load(&repo, GitEnvironmentPolicy::HonourCaller).unwrap();
    if case == "multivalue" {
        let stock = Command::new("git")
            .current_dir(path)
            .args(["config", "--null", "--get-all", "test.values"])
            .output()
            .unwrap();
        assert!(stock.status.success());
        let mut entries = overlay.multivar("test.values", None).unwrap();
        let mut actual = Vec::new();
        let mut population = 0;
        while let Some(entry) = entries.next() {
            let entry = entry.unwrap();
            actual.extend_from_slice(entry.value_bytes());
            actual.push(0);
            population += 1;
        }
        assert!(population > 1);
        assert_eq!(actual, stock.stdout);
    }
    if case == "identity" {
        let stock = Command::new("git")
            .current_dir(path)
            .args(["var", "GIT_COMMITTER_IDENT"])
            .output()
            .unwrap();
        assert!(stock.status.success());
        let committer = repo.committer_from_env().unwrap();
        assert!(String::from_utf8(stock.stdout).unwrap().starts_with(&format!(
            "{} <{}>",
            committer.name().unwrap(),
            committer.email().unwrap()
        )));
    }
    assert_eq!(fs::read(repo.path().join("config")).unwrap(), before);
    if !matches!(
        case.as_str(),
        "config-only" | "invalid-config-only" | "levels" | "nosystem" | "global"
    ) {
        let scrubbed =
            get_commit_identity(path.to_str().unwrap(), GitEnvironmentPolicy::ScrubInherited)
                .unwrap()
                .unwrap();
        assert_eq!(
            scrubbed.name,
            if matches!(case.as_str(), "gitdir" | "onbranch") {
                "Included"
            } else if matches!(case.as_str(), "precedence" | "worktree") {
                "Worktree"
            } else {
                "Local"
            }
        );
    }
}

#[test]
fn config_and_identity_sites_have_no_config_or_var_commands() {
    use syn::visit::Visit;
    #[derive(Default)]
    struct Audit {
        literals: usize,
        functions: usize,
        commands: Vec<String>,
    }
    impl<'ast> Visit<'ast> for Audit {
        fn visit_item_fn(&mut self, function: &'ast syn::ItemFn) {
            self.functions += 1;
            syn::visit::visit_item_fn(self, function);
        }
        fn visit_lit_str(&mut self, literal: &'ast syn::LitStr) {
            self.literals += 1;
            if matches!(literal.value().as_str(), "config" | "var") {
                self.commands.push(literal.value());
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for name in [
        "git_environment.rs",
        "commit.rs",
        "tags.rs",
        "local_pull_request_merge.rs",
        "cherry_pick.rs",
        "revert.rs",
    ] {
        let source = fs::read_to_string(root.join(name)).unwrap();
        let syntax = syn::parse_file(&source).unwrap();
        let mut audit = Audit::default();
        audit.visit_file(&syntax);
        assert!(audit.functions >= 5, "{name}: missing function population");
        assert!(audit.literals >= 10, "{name}: missing literal population");
        assert!(audit.commands.is_empty(), "{name}: {:?}", audit.commands);
    }
}
