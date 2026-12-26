use std::path::Path;

use git_engine::{MissingCredentialSource, TransportCheckpointPhase};
use git2::{Oid, Repository};
use shared_errors::Error;
use shared_types::SubmoduleAddRequest;
use test_support::{commit_path, isolate_ambient_git_config, signature};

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
    let stop_after_checkout = |_| {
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

    git_engine::set_submodule_url(&fixture.text("parent"), FOLDER, &fixture.text("other")).unwrap();

    assert_eq!(configured(), fixture.text("other"));
    assert_eq!(origin(), fixture.text("other"));
    let declarations = fixture.path("parent").join(DECLARATIONS);
    let text = std::fs::read_to_string(&declarations).unwrap();
    assert!(text.contains(&fixture.text("other")));
    assert!(
        git_engine::set_submodule_url(&fixture.text("parent"), FOLDER, "--upload-pack=x").is_err()
    );
    assert_eq!(std::fs::read_to_string(&declarations).unwrap(), text);

    std::fs::write(&declarations, text.replace(&fixture.text("other"), &fixture.text("source")))
        .unwrap();
    git_engine::sync_submodule_url(&fixture.text("parent"), FOLDER).unwrap();

    assert_eq!(configured(), fixture.text("source"));
    assert_eq!(origin(), fixture.text("source"));
}
