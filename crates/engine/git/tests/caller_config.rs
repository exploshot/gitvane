use std::{fs, process::Command};

use engine_git::{GitEnvironmentPolicy, get_commit_identity, list_tags};
use git2::{Repository, Signature};

mod git_environment {
    pub use engine_git::GitEnvironmentPolicy;
}

mod repository {
    pub fn open_repository(path: &str) -> Result<git2::Repository, shared_errors::Error> {
        git2::Repository::open(path).map_err(|error| shared_errors::Error::Git {
            operation: "fixture_open",
            detail: error.message().to_owned(),
        })
    }
}

#[path = "../src/caller_config.rs"]
mod implementation;

const CHILD: &str = "GITVANE_CALLER_CONFIG_CASE";

#[test]
fn caller_overlay_matches_git() {
    let cases = [
        "no-home",
        "signing-global",
        "signing-system",
        "cleared",
        "loaded",
        "invalid-global",
        "user-include",
        "readers",
        "bang",
        "old-trimmed",
        "invalid-escape",
        "relative-condition",
        "subsection-newline",
        "global-worktree",
        "missing",
        "roles",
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
        let output = test_support::test_process(&test_support::sibling_test("overlay_child"))
            .args(["--ignored", "--nocapture"])
            .env(CHILD, case)
            .output()
            .unwrap();
        test_support::assert_one_test_ran(&output);
    }
}

#[test]
#[ignore = "isolated environment fixture"]
fn overlay_child() {
    let case = std::env::var(CHILD).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let home = directory.path();
    unsafe {
        for level in [git2::ConfigLevel::System, git2::ConfigLevel::Global, git2::ConfigLevel::XDG]
        {
            git2::opts::set_search_path(level, home.to_str().unwrap()).unwrap();
        }
    }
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
            "loaded" => {}
            "no-home" => {
                std::env::remove_var("HOME");
                std::env::remove_var("GIT_CONFIG_GLOBAL");
            }
            "signing-global" => {
                std::env::set_var("GIT_CONFIG_PARAMETERS", "'user.signingkey=overlay'");
            }
            "signing-system" => {
                fs::write(home.join("gitconfig"), "[user]\nsigningkey = system-key\n").unwrap();
                fs::write(&system, "[user]\nsigningkey = system-key\n").unwrap();
            }
            "cleared" => {
                config.set_str("core.sshCommand", "repository-ssh").unwrap();
                fs::write(home.join(".gitconfig"), "[core]\nsshCommand = global-ssh\n").unwrap();
                fs::write(&global, "[core]\nsshCommand = global-ssh\n").unwrap();
            }
            "invalid-global" => fs::write(&global, "[broken").unwrap(),
            "user-include" => {
                let output = Command::new("id").arg("-un").output().unwrap();
                assert!(output.status.success());
                let user = String::from_utf8(output.stdout).unwrap();
                std::env::set_var(
                    "GIT_CONFIG_PARAMETERS",
                    format!("'include.path=~{}/gitvane-4314-absent'", user.trim()),
                );
            }
            "readers" => std::env::set_var(
                "GIT_CONFIG_PARAMETERS",
                "'remote.overlay.url=/overlay' 'branch.topic.remote=overlay' 'branch.topic.merge=refs/heads/topic' 'commit.gpgsign=true'",
            ),
            "bang" => {
                let output = Command::new("git")
                    .args([
                        "-c",
                        "alias.x=!true",
                        "-c",
                        "alias.capture=!printf '%s' \"$GIT_CONFIG_PARAMETERS\"",
                        "capture",
                    ])
                    .current_dir(repo.workdir().unwrap())
                    .output()
                    .unwrap();
                assert!(output.status.success());
                std::env::set_var(
                    "GIT_CONFIG_PARAMETERS",
                    String::from_utf8(output.stdout).unwrap(),
                );
            }
            "old-trimmed" => std::env::set_var("GIT_CONFIG_PARAMETERS", "' tag.sort =-refname'"),
            "invalid-escape" => {
                std::env::set_var("GIT_CONFIG_PARAMETERS", "'alias.x'='ref\\\\'name'")
            }
            "relative-condition" => {
                std::env::set_var("GIT_CONFIG_PARAMETERS", "'includeIf.gitdir:./x.path=anything'")
            }
            "subsection-newline" => {
                std::env::set_var("GIT_CONFIG_PARAMETERS", "'test.a\nb.value=x'")
            }
            "global-worktree" => {
                fs::write(&global, "[extensions]\nworktreeConfig = true\n").unwrap();
                fs::write(repo.path().join("config.worktree"), "[user]\nname = Wrong\n").unwrap();
            }
            "missing" | "roles" => {
                config.remove("user.name").unwrap();
                config.remove("user.email").unwrap();
                fs::write(&global, "").unwrap();
                std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
                if case == "roles" {
                    config.set_str("author.name", "Role Author").unwrap();
                    config.set_str("author.email", "author@example.test").unwrap();
                    config.set_str("committer.name", "Role Committer").unwrap();
                    config.set_str("committer.email", "committer@example.test").unwrap();
                }
            }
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
                    format!("gitdir:{}", repo.path().to_str().unwrap().trim_end_matches('/'))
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
                config.remove("user.email").unwrap();
                std::env::set_var("EMAIL", "fallback@example.test");
                fs::write(&global, "[user]\nuseConfigOnly = true\n").unwrap();
                std::env::set_var("GIT_CONFIG_NOSYSTEM", "1");
            }
            _ => panic!("unknown case"),
        }
    }
    if case == "loaded" {
        let opened = implementation::open(
            repo.workdir().unwrap().to_str().unwrap(),
            GitEnvironmentPolicy::HonourCaller,
        )
        .unwrap();
        unsafe { std::env::set_var("GIT_CONFIG_PARAMETERS", "'invalid") };
        let loaded =
            implementation::load(Some(&opened), GitEnvironmentPolicy::HonourCaller).unwrap();
        assert_eq!(loaded.get_string("user.name").unwrap(), "Local");
        return;
    }
    if case == "no-home" {
        assert!(std::env::var_os("HOME").is_none());
        assert_eq!(git2::Config::find_global().unwrap_err().code(), git2::ErrorCode::NotFound);
        let loaded = implementation::load(Some(&repo), GitEnvironmentPolicy::HonourCaller).unwrap();
        assert_eq!(loaded.get_string("user.name").unwrap(), "Local");
        assert_eq!(
            loaded.open_level(git2::ConfigLevel::System).unwrap().get_string("user.name").unwrap(),
            "System"
        );
        assert!(engine_git::set_global_signing_value("user.signingkey", "key").is_err());
    }
    if case == "cleared" {
        assert_eq!(repo.config().unwrap().get_string("core.sshCommand").unwrap(), "repository-ssh");
        repo.set_config(&git2::Config::new().unwrap()).unwrap();
        for path in [repo.commondir().join("config"), home.join(".gitconfig")] {
            assert!(fs::read_to_string(path).unwrap().contains("sshCommand"));
        }
        let loaded =
            implementation::load(Some(&repo), GitEnvironmentPolicy::ScrubInherited).unwrap();
        assert_eq!(
            loaded.get_string("core.sshCommand").unwrap_err().code(),
            git2::ErrorCode::NotFound
        );
        return;
    }
    if matches!(case.as_str(), "signing-global" | "signing-system") {
        if case == "signing-global" {
            engine_git::set_global_signing_value("user.signingkey", "settings-key").unwrap();
        }
        for policy in [GitEnvironmentPolicy::ScrubInherited, GitEnvironmentPolicy::HonourCaller] {
            let settings = engine_git::get_signing_settings(None, policy).unwrap();
            assert_eq!(
                settings.global.key.as_deref(),
                (case == "signing-global").then_some("settings-key")
            );
        }
        return;
    }
    if case == "readers" {
        let path = repo.workdir().unwrap().to_str().unwrap();
        assert_eq!(
            engine_git::pull_remote_name(path, GitEnvironmentPolicy::HonourCaller)
                .unwrap()
                .as_deref(),
            Some("overlay")
        );
        assert_eq!(
            engine_git::subtree_source(path, "overlay", GitEnvironmentPolicy::HonourCaller)
                .unwrap()
                .url,
            "/overlay"
        );
        assert!(
            implementation::load(None, GitEnvironmentPolicy::HonourCaller)
                .unwrap()
                .get_bool("commit.gpgsign")
                .unwrap()
        );
        let settings =
            engine_git::get_signing_settings(Some(path), GitEnvironmentPolicy::HonourCaller)
                .unwrap();
        assert_eq!(settings.effective.unwrap().commit_sign.value.as_deref(), Some("true"));
        let opened = implementation::open(path, GitEnvironmentPolicy::HonourCaller).unwrap();
        assert_eq!(
            opened.branch_upstream_remote("refs/heads/topic").unwrap().as_str().unwrap(),
            "overlay"
        );
        assert_eq!(
            implementation::load(Some(&opened), GitEnvironmentPolicy::ScrubInherited)
                .unwrap()
                .get_string("branch.topic.remote")
                .unwrap(),
            "overlay"
        );
        assert_eq!(
            opened.branch_upstream_remote("refs/heads/topic").unwrap().as_str().unwrap(),
            "overlay"
        );
        assert!(
            engine_git::pull_remote_name(path, GitEnvironmentPolicy::ScrubInherited)
                .unwrap()
                .is_none()
        );
    }
    let before = fs::read(repo.path().join("config")).unwrap();
    let path = repo.workdir().unwrap();
    let stock = Command::new("git").current_dir(path).args(["tag", "--list"]).output().unwrap();
    let actual = list_tags(path.to_str().unwrap(), GitEnvironmentPolicy::HonourCaller);
    if matches!(
        case.as_str(),
        "invalid-global"
            | "relative"
            | "malformed"
            | "invalid-escape"
            | "relative-condition"
            | "subsection-newline"
    ) {
        if case != "relative-condition" {
            assert!(!stock.status.success());
        }
        assert_eq!(
            list_tags(path.to_str().unwrap(), GitEnvironmentPolicy::ScrubInherited).unwrap().names,
            ["v1", "v10", "v2"]
        );
        assert!(matches!(
            actual,
            Err(shared_errors::Error::Git { .. }) | Err(shared_errors::Error::Validation { .. })
        ));
        return;
    }
    if case != "invalid-config-only" {
        assert!(stock.status.success(), "{}", String::from_utf8_lossy(&stock.stderr));
        let stock_tags: Vec<_> =
            String::from_utf8(stock.stdout).unwrap().lines().map(str::to_owned).collect();
        assert_eq!(stock_tags.len(), repo.tag_names(None).unwrap().len());
        assert!(!stock_tags.is_empty());
        if case == "nosystem" {
            assert_eq!(actual.unwrap().names, ["v1", "v2", "v10"]);
        } else {
            assert_eq!(actual.unwrap().names, stock_tags);
        }
    }
    let stock =
        Command::new("git").current_dir(path).args(["var", "GIT_AUTHOR_IDENT"]).output().unwrap();
    let actual = get_commit_identity(path.to_str().unwrap(), GitEnvironmentPolicy::HonourCaller);
    if matches!(case.as_str(), "missing" | "config-only") {
        assert!(!stock.status.success());
        assert_eq!(actual.unwrap(), None);
        assert_eq!(
            get_commit_identity(path.to_str().unwrap(), GitEnvironmentPolicy::ScrubInherited)
                .unwrap(),
            None
        );
    } else if case == "invalid-config-only" {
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
    let overlay = implementation::load(Some(&repo), GitEnvironmentPolicy::HonourCaller).unwrap();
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
    let scrubbed = implementation::load(Some(&repo), GitEnvironmentPolicy::ScrubInherited).unwrap();
    assert_eq!(scrubbed.get_string("user.name").ok(), config.get_string("user.name").ok());
    assert_eq!(
        repo.config().unwrap().get_string("user.name").ok(),
        config.get_string("user.name").ok()
    );
    if case == "roles" {
        assert_eq!(
            implementation::signature(&repo, GitEnvironmentPolicy::ScrubInherited, false)
                .unwrap()
                .name()
                .unwrap(),
            "Role Committer"
        );
        assert_eq!(
            get_commit_identity(path.to_str().unwrap(), GitEnvironmentPolicy::ScrubInherited)
                .unwrap()
                .unwrap()
                .name,
            "Role Author"
        );
    }
    if case == "identity" {
        let output = Command::new("git")
            .current_dir(path)
            .args(["var", "GIT_COMMITTER_IDENT"])
            .output()
            .unwrap();
        assert!(output.status.success());
        let opened =
            implementation::open(path.to_str().unwrap(), GitEnvironmentPolicy::HonourCaller)
                .unwrap();
        let committer = opened.committer_from_env().unwrap();
        assert!(String::from_utf8(output.stdout).unwrap().starts_with(&format!(
            "{} <{}>",
            committer.name().unwrap(),
            committer.email().unwrap()
        )));
    }
    assert_eq!(fs::read(repo.path().join("config")).unwrap(), before);
    if !matches!(
        case.as_str(),
        "missing"
            | "roles"
            | "config-only"
            | "invalid-config-only"
            | "levels"
            | "nosystem"
            | "global"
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
fn buffer_rejects_null_required_arguments() {
    unsafe extern "C" {
        fn git_config_new(out: *mut *mut std::ffi::c_void) -> i32;
        fn git_config_free(config: *mut std::ffi::c_void);
        fn git_config_add_buffer(
            config: *mut std::ffi::c_void,
            contents: *const u8,
            len: usize,
            level: i32,
            repo: *const std::ffi::c_void,
        ) -> i32;
    }
    let _initialized = git2::Config::new().unwrap();
    unsafe {
        assert!(
            git_config_add_buffer(
                std::ptr::null_mut(),
                c"".as_ptr().cast(),
                0,
                7,
                std::ptr::null()
            ) < 0
        );
        let mut config = std::ptr::null_mut();
        assert_eq!(git_config_new(&mut config), 0);
        let result = git_config_add_buffer(config, std::ptr::null(), 0, 7, std::ptr::null());
        git_config_free(config);
        assert!(result < 0);
    }
}

#[test]
fn vendored_config_public_methods_have_documentation() {
    use syn::visit::Visit;
    #[derive(Default)]
    struct Audit {
        population: usize,
        missing: Vec<String>,
    }
    impl<'ast> Visit<'ast> for Audit {
        fn visit_impl_item_fn(&mut self, item: &'ast syn::ImplItemFn) {
            if matches!(item.vis, syn::Visibility::Public(_)) {
                self.population += 1;
                if !item.attrs.iter().any(|attr| attr.path().is_ident("doc")) {
                    self.missing.push(item.sig.ident.to_string());
                }
            }
            syn::visit::visit_impl_item_fn(self, item);
        }
    }
    let source = fs::read_to_string(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../vendor/git2/src/config.rs"),
    )
    .unwrap();
    let mut audit = Audit::default();
    audit.visit_file(&syn::parse_file(&source).unwrap());
    assert!(audit.population >= 3);
    assert!(audit.missing.is_empty(), "{:?}", audit.missing);
}

#[test]
fn configuration_readers_reuse_the_open_handle() {
    use syn::visit::Visit;
    #[derive(Default)]
    struct Audit {
        calls: usize,
        reloads: Vec<String>,
    }
    impl<'ast> Visit<'ast> for Audit {
        fn visit_expr_call(&mut self, call: &'ast syn::ExprCall) {
            self.calls += 1;
            if let syn::Expr::Path(path) = call.func.as_ref() {
                let names: Vec<_> =
                    path.path.segments.iter().map(|part| part.ident.to_string()).collect();
                if names.ends_with(&["caller_config".into(), "load".into()])
                    || names.last().is_some_and(|name| {
                        matches!(
                            name.as_str(),
                            "configured_hooks_path"
                                | "configured_pull_value"
                                | "configured_bool_value"
                                | "caller_fetch_values"
                        )
                    })
                {
                    self.reloads.push(names.join("::"));
                }
            }
            syn::visit::visit_expr_call(self, call);
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for name in [
        "git_environment.rs",
        "tags.rs",
        "pull.rs",
        "push_target.rs",
        "remotes.rs",
        "ssh_session.rs",
    ] {
        let syntax = syn::parse_file(&fs::read_to_string(root.join(name)).unwrap()).unwrap();
        let mut audit = Audit::default();
        audit.visit_file(&syntax);
        assert!(audit.calls > 0, "{name}: missing calls");
        assert!(audit.reloads.is_empty(), "{name}: {:?}", audit.reloads);
    }
}

const TRUSTED_FOLDER: &str = "GITVANE_TEST_TRUSTED_FOLDER";
const TRUST_CHILD: &str = "caller_config::trust_folder_child";

#[test]
#[ignore = "isolated child reads HOME from its own environment"]
fn trust_folder_child() {
    let folder = std::env::var_os(TRUSTED_FOLDER).unwrap();
    engine_git::trust_folder(std::path::Path::new(&folder)).unwrap();
    engine_git::trust_folder(std::path::Path::new(&folder)).unwrap();
}

#[test]
fn trusting_a_folder_adds_it_beside_the_folders_already_trusted() {
    let home = tempfile::tempdir().unwrap();
    let file = home.path().join(".gitconfig");
    std::fs::write(&file, "[safe]\n\tdirectory = /already/trusted\n").unwrap();
    let folder = home.path().join("someone-elses");

    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", TRUST_CHILD, "--ignored"])
        .env("HOME", home.path())
        .env(TRUSTED_FOLDER, &folder)
        .status()
        .unwrap();
    assert!(status.success());

    let config = git2::Config::open(&file).unwrap();
    let mut trusted = Vec::new();
    config
        .multivar("safe.directory", None)
        .unwrap()
        .for_each(|entry| trusted.push(entry.value().unwrap().to_owned()))
        .unwrap();
    assert_eq!(trusted, ["/already/trusted", folder.to_str().unwrap()]);
}

#[test]
fn a_folder_that_would_trust_more_than_itself_is_never_written() {
    let refused = ["*", "/srv/share/*", "relative", "/srv/a\nb", "/srv/a\rb"];
    for folder in refused {
        assert!(engine_git::trust_folder(std::path::Path::new(folder)).is_err(), "{folder:?}");
    }
}

#[test]
fn trust_is_offered_only_for_the_folder_that_would_then_open() {
    let root = tempfile::tempdir().unwrap();
    let outer = root.path().canonicalize().unwrap().join("outer");
    let repository = git2::Repository::init(&outer).unwrap();
    let bare = outer.join("mirror.git");
    git2::Repository::init_bare(&bare).unwrap();
    let linked = outer.join("linked");
    std::fs::create_dir(&linked).unwrap();
    std::fs::write(linked.join(".git"), "gitdir: ../.git\n").unwrap();
    let offered = |start: &std::path::Path, refused: &std::path::Path| {
        engine_git::trustable_folder(start, refused).unwrap()
    };

    assert_eq!(offered(&outer, &outer.join(".git")), Some(outer.clone()));
    assert_eq!(offered(&bare, &bare), Some(bare.clone()));
    assert_eq!(offered(&bare, &outer), None);
    assert_eq!(offered(&linked, &linked), None);
    repository.config().unwrap().set_str("core.worktree", "/elsewhere").unwrap();
    assert_eq!(offered(&outer, &outer), None);
}
