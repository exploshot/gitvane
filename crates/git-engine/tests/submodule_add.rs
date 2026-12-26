use std::path::Path;

use git_engine::{MissingCredentialSource, TransportCheckpointPhase};
use git2::{Oid, Repository};
use shared_errors::Error;
use shared_types::SubmoduleAddRequest;
use test_support::{commit_path, isolate_ambient_git_config, signature, write_and_stage};

const FOLDER: &str = "vendor/lib";
const MODULES: &str = ".git/modules/vendor/lib";
const CONFIG_KEY: &str = "submodule.vendor/lib.url";
const DECLARATIONS: &str = ".gitmodules";
const FILE: &str = "library.txt";

struct Fixture {
    directory: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        isolate_ambient_git_config();
        let fixture = Self { directory: tempfile::tempdir().unwrap() };
        for name in ["parent", "source", "other"] {
            let repository = Repository::init(fixture.path(name)).unwrap();
            let author = signature("Fixture", "fixture@example.test");
            commit_path(&repository, FILE, name, name, &author);
        }
        fixture
    }

    fn path(&self, name: &str) -> std::path::PathBuf {
        self.directory.path().canonicalize().unwrap().join(name)
    }

    fn text(&self, name: &str) -> String {
        self.path(name).to_str().unwrap().to_owned()
    }

    fn parent(&self) -> Repository {
        Repository::open(self.path("parent")).unwrap()
    }

    fn head(&self, name: &str) -> Oid {
        Repository::open(self.path(name)).unwrap().head().unwrap().target().unwrap()
    }

    fn add(&self, path: &str, branch: Option<&str>) -> Result<(), Error> {
        self.add_checked(path, branch, &|_| Ok(()))
    }

    fn add_checked(
        &self,
        path: &str,
        branch: Option<&str>,
        checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let request = SubmoduleAddRequest {
            url: self.text("source"),
            path: path.to_owned(),
            branch: branch.map(str::to_owned),
            resolved_url: None,
        };
        git_engine::add_submodule(
            &self.text("parent"),
            &request,
            &MissingCredentialSource,
            &|_, _| Ok(()),
            checkpoint,
        )
    }

    fn assert_nothing_left(&self) {
        let parent = self.path("parent");
        assert!(!parent.join("vendor").exists());
        assert!(!parent.join(DECLARATIONS).exists());
        assert!(!parent.join(MODULES).exists());
        assert!(self.parent().config().unwrap().get_string(CONFIG_KEY).is_err());
        assert!(self.parent().index().unwrap().get_path(Path::new(FOLDER), 0).is_none());
    }
}

#[test]
fn an_added_submodule_is_staged_and_removing_it_takes_the_add_back() {
    let fixture = Fixture::new();
    let before = fixture.head("parent");

    fixture.add(FOLDER, None).unwrap();

    let parent = fixture.parent();
    let index = parent.index().unwrap();
    let entry = index.get_path(Path::new(FOLDER), 0).unwrap();
    assert_eq!(entry.id, fixture.head("source"));
    assert!(index.get_path(Path::new(DECLARATIONS), 0).is_some());
    assert_eq!(fixture.head("parent"), before);
    let child = fixture.path("parent").join(FOLDER);
    assert_eq!(std::fs::read_to_string(child.join(FILE)).unwrap(), "source");
    assert!(child.join(".git").is_file());
    let opened = Repository::open(&child).unwrap();
    assert_eq!(opened.path(), fixture.path("parent").join(MODULES).join(""));
    assert_eq!(parent.config().unwrap().get_string(CONFIG_KEY).unwrap(), fixture.text("source"));

    git_engine::remove_submodule(&fixture.text("parent"), FOLDER).unwrap();

    assert!(!fixture.path("parent").join(DECLARATIONS).exists());
    assert!(!fixture.path("parent").join(MODULES).exists());
    assert!(fixture.parent().statuses(None).unwrap().is_empty());
}

#[test]
fn a_failed_add_leaves_nothing_behind() {
    let fixture = Fixture::new();

    assert!(fixture.add(FOLDER, Some("absent")).is_err());
    fixture.assert_nothing_left();

    let checked_out = fixture.path("parent").join(FOLDER).join(FILE);
    let stop_after_checkout = |_: TransportCheckpointPhase| {
        if checked_out.exists() {
            return Err(Error::Validation { reason: "stopped".to_owned() });
        }
        Ok(())
    };
    let stopped = fixture.add_checked(FOLDER, None, &stop_after_checkout);
    assert!(matches!(stopped, Err(Error::Validation { reason }) if reason == "stopped"));
    fixture.assert_nothing_left();

    std::fs::write(fixture.path("parent").join(".git/index.lock"), "").unwrap();
    assert!(fixture.add(FOLDER, None).is_err());
    fixture.assert_nothing_left();
}

#[test]
fn a_taken_name_and_a_hostile_folder_are_refused() {
    let fixture = Fixture::new();
    std::os::unix::fs::symlink(fixture.path("other"), fixture.path("parent").join("link")).unwrap();

    for hostile in ["../out", "-x", "vendor/-x", ".git/x", "link/lib", "/absolute", "a\\b"] {
        assert!(fixture.add(hostile, None).is_err(), "{hostile}");
    }
    assert!(fixture.add(FILE, None).is_err());
    assert!(fixture.add(FOLDER, Some("-x")).is_err());
    fixture.assert_nothing_left();

    fixture.add(FOLDER, None).unwrap();
    let declarations = std::fs::read(fixture.path("parent").join(DECLARATIONS)).unwrap();
    assert!(fixture.add(FOLDER, None).is_err());
    assert_eq!(std::fs::read(fixture.path("parent").join(DECLARATIONS)).unwrap(), declarations);
}

#[test]
fn a_changed_address_reaches_the_configuration_and_the_child() {
    let fixture = Fixture::new();
    fixture.add(FOLDER, None).unwrap();
    let configured = || fixture.parent().config().unwrap().get_string(CONFIG_KEY).unwrap();
    let origin = || {
        let child = Repository::open(fixture.path("parent").join(FOLDER)).unwrap();
        child.find_remote("origin").unwrap().url().unwrap().to_owned()
    };

    git_engine::set_submodule_url(&fixture.text("parent"), FOLDER, &fixture.text("other"), None)
        .unwrap();

    assert_eq!(configured(), fixture.text("other"));
    assert_eq!(origin(), fixture.text("other"));
    let declarations = fixture.path("parent").join(DECLARATIONS);
    let text = std::fs::read_to_string(&declarations).unwrap();
    assert!(text.contains(&fixture.text("other")));
    assert!(
        git_engine::set_submodule_url(&fixture.text("parent"), FOLDER, "--upload-pack=x", None)
            .is_err()
    );
    assert_eq!(std::fs::read_to_string(&declarations).unwrap(), text);

    std::fs::write(&declarations, text.replace(&fixture.text("other"), &fixture.text("source")))
        .unwrap();
    git_engine::sync_submodule_url(&fixture.text("parent"), FOLDER).unwrap();

    assert_eq!(configured(), fixture.text("source"));
    assert_eq!(origin(), fixture.text("source"));
}

#[test]
fn work_staged_and_files_made_during_the_download_are_kept() {
    let fixture = Fixture::new();
    let parent = fixture.path("parent");
    let checked_out = parent.join(FOLDER).join(FILE);
    let meanwhile = |_: TransportCheckpointPhase| {
        if checked_out.exists() {
            write_and_stage(&fixture.parent(), "staged.txt", "staged");
        }
        Ok(())
    };

    fixture.add_checked(FOLDER, None, &meanwhile).unwrap();

    let index = fixture.parent().index().unwrap();
    assert!(index.get_path(Path::new("staged.txt"), 0).is_some());
    assert!(index.get_path(Path::new(FOLDER), 0).is_some());
}

#[test]
fn a_cancelled_add_leaves_edits_and_neighbours_alone() {
    let fixture = Fixture::new();
    let parent = fixture.path("parent");
    let checked_out = parent.join(FOLDER).join(FILE);
    let neighbour = parent.join("vendor/neighbour.txt");
    let cancel = |_: TransportCheckpointPhase| {
        if checked_out.exists() {
            std::fs::write(parent.join(DECLARATIONS), "# mine\n").unwrap();
            std::fs::write(&neighbour, "mine").unwrap();
            return Err(Error::Validation { reason: "stopped".to_owned() });
        }
        Ok(())
    };

    assert!(fixture.add_checked(FOLDER, None, &cancel).is_err());

    assert_eq!(std::fs::read_to_string(parent.join(DECLARATIONS)).unwrap(), "# mine\n");
    assert_eq!(std::fs::read_to_string(&neighbour).unwrap(), "mine");
    assert!(!parent.join(FOLDER).exists());
    assert!(!parent.join(MODULES).exists());
}

#[test]
fn unstaged_declarations_and_a_folder_differing_only_in_case_are_refused() {
    let fixture = Fixture::new();
    let parent = fixture.path("parent");
    fixture.parent().config().unwrap().set_bool("core.ignorecase", true).unwrap();
    fixture.add(FOLDER, None).unwrap();
    std::fs::remove_dir_all(parent.join(FOLDER)).unwrap();
    std::fs::remove_dir_all(parent.join(".git/modules")).unwrap();

    assert!(fixture.add("Vendor/Lib", None).is_err());

    let declarations = parent.join(DECLARATIONS);
    let mut text = std::fs::read_to_string(&declarations).unwrap();
    text.push_str("# unstaged\n");
    std::fs::write(&declarations, &text).unwrap();
    assert!(fixture.add("vendor/second", None).is_err());
    std::fs::remove_file(&declarations).unwrap();
    assert!(fixture.add("vendor/second", None).is_err());
    assert!(!declarations.exists());
}

#[test]
fn a_relative_address_stays_relative_in_the_declarations_only() {
    let fixture = Fixture::new();
    let request = |resolved_url: Option<String>| SubmoduleAddRequest {
        url: "../source".to_owned(),
        path: FOLDER.to_owned(),
        branch: None,
        resolved_url,
    };
    let add = |request: SubmoduleAddRequest| {
        git_engine::add_submodule(
            &fixture.text("parent"),
            &request,
            &MissingCredentialSource,
            &|_, _| Ok(()),
            &|_| Ok(()),
        )
    };
    assert!(add(request(None)).is_err());
    fixture.parent().remote("origin", &fixture.text("app.git")).unwrap();
    assert!(add(request(Some(fixture.text("other")))).is_err());
    fixture.assert_nothing_left();

    add(request(Some(fixture.text("source")))).unwrap();

    let parent = fixture.path("parent");
    let text = std::fs::read_to_string(parent.join(DECLARATIONS)).unwrap();
    assert!(text.contains("url = ../source"));
    let configured = fixture.parent().config().unwrap().get_string(CONFIG_KEY).unwrap();
    assert_eq!(configured, fixture.text("source"));
    let child = Repository::open(parent.join(FOLDER)).unwrap();
    assert_eq!(child.find_remote("origin").unwrap().url().unwrap(), fixture.text("source"));
}

#[test]
fn an_add_from_an_empty_repository_leaves_nothing_behind() {
    let fixture = Fixture::new();
    Repository::init_bare(fixture.path("empty.git")).unwrap();
    let request = SubmoduleAddRequest {
        url: fixture.text("empty.git"),
        path: FOLDER.to_owned(),
        branch: None,
        resolved_url: None,
    };

    let added = git_engine::add_submodule(
        &fixture.text("parent"),
        &request,
        &MissingCredentialSource,
        &|_, _| Ok(()),
        &|_| Ok(()),
    );

    assert!(added.is_err());
    fixture.assert_nothing_left();
    fixture.add(FOLDER, None).unwrap();
}

#[test]
fn a_pull_request_remote_and_an_unusable_upstream_are_never_the_base() {
    let fixture = Fixture::new();
    let parent = fixture.parent();
    let branch = parent.head().unwrap().shorthand().unwrap().to_owned();
    let listed =
        || git_engine::list_submodules(&fixture.text("parent"), || Ok(())).unwrap().address_base;
    parent.remote("fork-owner", &fixture.text("fork/app.git")).unwrap();
    let mut config = parent.config().unwrap();
    config.set_bool("remote.fork-owner.gitvanePullRequest", true).unwrap();
    config.set_str(&format!("branch.{branch}.merge"), "refs/heads/topic").unwrap();
    config.set_str(&format!("branch.{branch}.remote"), "fork-owner").unwrap();
    assert_eq!(listed(), None);

    parent.remote("origin", &fixture.text("app.git")).unwrap();
    assert_eq!(listed(), Some(fixture.text("app.git")));

    config.set_str(&format!("branch.{branch}.remote"), &fixture.text("fork/app.git")).unwrap();
    assert_eq!(listed(), Some(fixture.text("app.git")));

    parent.remote_rename("origin", "one").unwrap();
    parent.remote("two", &fixture.text("two.git")).unwrap();
    assert_eq!(listed(), None);
    let refused = git_engine::submodule_address(&fixture.text("parent"), "../source");
    assert!(matches!(refused, Err(Error::Validation { reason }) if reason.contains("one, two")));
}
