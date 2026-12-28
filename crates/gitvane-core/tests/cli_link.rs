use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use gitvane_core::cli_link::{CliLink, cli_link, remove_cli_link, set_up_cli_link};

struct Install {
    root: tempfile::TempDir,
    executable: PathBuf,
    bundled: PathBuf,
    folder: PathBuf,
}

impl Install {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let binaries = root.path().join("GitVane.app/Contents/MacOS");
        let folder = root.path().join("bin");
        fs::create_dir_all(&binaries).unwrap();
        fs::create_dir(&folder).unwrap();
        fs::write(binaries.join("gv"), "gv").unwrap();
        let executable = binaries.join("gitvane-gpui");
        Self { bundled: binaries.join("gv"), executable, folder, root }
    }

    fn folders(&self) -> Vec<PathBuf> {
        vec![self.root.path().join("absent"), self.folder.clone()]
    }

    fn state(&self) -> Option<CliLink> {
        cli_link(&self.executable, &self.folders()).unwrap()
    }

    fn at(&self) -> PathBuf {
        self.folder.join("gv")
    }
}

#[test]
fn a_link_is_created_and_removed() {
    let install = Install::new();
    assert_eq!(install.state(), Some(CliLink::NotSetUp { at: install.at() }));
    set_up_cli_link(&install.executable, &install.folders()).unwrap();
    assert_eq!(fs::read_link(install.at()).unwrap(), install.bundled);
    assert_eq!(install.state(), Some(CliLink::SetUp { at: install.at() }));
    remove_cli_link(&install.at()).unwrap();
    assert!(fs::symlink_metadata(install.at()).is_err());
}

#[test]
fn a_foreign_file_is_kept() {
    let install = Install::new();
    fs::write(install.at(), "theirs").unwrap();
    assert_eq!(install.state(), Some(CliLink::Foreign { at: install.at() }));
    assert!(set_up_cli_link(&install.executable, &install.folders()).is_err());
    assert!(remove_cli_link(&install.at()).is_err());
    assert_eq!(fs::read_to_string(install.at()).unwrap(), "theirs");
}

#[test]
fn a_foreign_link_is_kept() {
    let install = Install::new();
    let theirs = Path::new("/nowhere/bin/gv");
    symlink(theirs, install.at()).unwrap();
    assert_eq!(install.state(), Some(CliLink::Foreign { at: install.at() }));
    assert!(set_up_cli_link(&install.executable, &install.folders()).is_err());
    assert!(remove_cli_link(&install.at()).is_err());
    assert_eq!(fs::read_link(install.at()).unwrap(), theirs);
}

#[test]
fn a_link_to_a_moved_app_is_replaced() {
    let install = Install::new();
    symlink("/nowhere/GitVane.app/Contents/MacOS/gv", install.at()).unwrap();
    assert_eq!(install.state(), Some(CliLink::Broken { at: install.at() }));
    set_up_cli_link(&install.executable, &install.folders()).unwrap();
    assert_eq!(fs::read_link(install.at()).unwrap(), install.bundled);
}

#[test]
fn an_unwritable_folder_gives_the_command() {
    let install = Install::new();
    fs::set_permissions(&install.folder, fs::Permissions::from_mode(0o555)).unwrap();
    let state = install.state();
    let refused = set_up_cli_link(&install.executable, &install.folders());
    fs::set_permissions(&install.folder, fs::Permissions::from_mode(0o755)).unwrap();
    let command =
        format!("sudo ln -s '{}' '{}'", install.bundled.display(), install.at().display());
    assert_eq!(state, Some(CliLink::NeedsCommand { command }));
    assert!(refused.is_err());
}

#[test]
fn a_disk_image_is_refused() {
    let install = Install::new();
    for executable in [
        "/Volumes/GitVane/GitVane.app/Contents/MacOS/gitvane-gpui",
        "/private/var/folders/x/AppTranslocation/y/d/GitVane.app/Contents/MacOS/gitvane-gpui",
    ] {
        let executable = Path::new(executable);
        assert_eq!(
            cli_link(executable, &install.folders()).unwrap(),
            Some(CliLink::MoveToApplications)
        );
        assert!(set_up_cli_link(executable, &install.folders()).is_err());
    }
    assert!(fs::symlink_metadata(install.at()).is_err());
}

#[test]
fn a_copy_without_gv_is_a_state_and_not_an_error() {
    let install = Install::new();
    fs::remove_file(&install.bundled).unwrap();
    assert_eq!(install.state(), Some(CliLink::NotBundled));
    assert!(set_up_cli_link(&install.executable, &install.folders()).is_err());
    assert!(fs::symlink_metadata(install.at()).is_err());
}
