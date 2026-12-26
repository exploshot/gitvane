use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use gitvane_core::app_install::{
    BundleInfo, BundleTools, Starting, Startup, UpdateNotice, UpdateRequest, download_update,
    go_back_to_copy, recover_update, stage_update, start_failed, take_notice, try_update_again,
};
use providers::app_releases::ReleaseSource;
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};
use store::APP_IDENTIFIER;
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine};

const IMAGE: &[u8] = b"image";

struct FakeTools {
    identifier: &'static str,
    full_disk: bool,
}

fn failed(error: std::io::Error) -> Error {
    Error::Validation { reason: error.to_string() }
}

fn executable() -> Vec<u8> {
    let cpu: u32 = if cfg!(target_arch = "aarch64") { 0x0100_000c } else { 0x0100_0007 };
    [[0xcf, 0xfa, 0xed, 0xfe], cpu.to_le_bytes()].concat()
}

impl BundleTools for FakeTools {
    fn attach(&self, _: &Path, mount: &Path) -> Result<()> {
        let binaries = mount.join("GitVane.app/Contents/MacOS");
        fs::create_dir_all(&binaries).map_err(failed)?;
        fs::write(binaries.join("gitvane-gpui"), executable()).map_err(failed)
    }

    fn detach(&self, mount: &Path) -> Result<()> {
        fs::remove_dir_all(mount).map_err(failed)
    }

    fn info(&self, _: &Path) -> Result<BundleInfo> {
        Ok(BundleInfo {
            identifier: self.identifier.to_owned(),
            release_tag: "v0.2.0".to_owned(),
            executable: "gitvane-gpui".to_owned(),
        })
    }

    fn verify_signature(&self, _: &Path) -> Result<()> {
        Ok(())
    }

    fn copy(&self, _: &Path, to: &Path) -> Result<()> {
        let binaries = to.join("Contents/MacOS");
        fs::create_dir_all(&binaries).map_err(failed)?;
        fs::write(binaries.join("gitvane-gpui"), executable()).map_err(failed)?;
        match self.full_disk {
            true => Err(Error::Validation { reason: "no space left".to_owned() }),
            false => Ok(()),
        }
    }

    fn launch(&self, _: &Path) -> Result<()> {
        Ok(())
    }

    fn process_name(&self, _: u32) -> Result<String> {
        Ok("gv".to_owned())
    }
}

fn request(folder: &Path, installed_tag: &str) -> std::io::Result<UpdateRequest> {
    let work = folder.join("updates");
    fs::create_dir_all(&work)?;
    fs::write(work.join("GitVane.dmg"), IMAGE)?;
    let digest: String = Sha256::digest(IMAGE).iter().map(|byte| format!("{byte:02x}")).collect();
    fs::write(work.join("SHA256SUMS"), format!("{digest}  GitVane.dmg\n"))?;
    Ok(UpdateRequest {
        work,
        app: folder.join("GitVane.app"),
        version: "0.2.0".to_owned(),
        installed_tag: installed_tag.to_owned(),
    })
}

#[test]
fn only_a_matching_newer_gitvane_is_staged() -> std::io::Result<()> {
    let folder = tempfile::tempdir()?;
    let staged = folder.path().join(".GitVane.update.app");
    let good = FakeTools { identifier: APP_IDENTIFIER, full_disk: false };
    let foreign = FakeTools { identifier: "dev.other.app", full_disk: false };
    let full = FakeTools { identifier: APP_IDENTIFIER, full_disk: true };
    assert!(stage_update(&good, request(folder.path(), "v0.3.0")?).is_err());
    assert!(stage_update(&foreign, request(folder.path(), "v0.1.0")?).is_err());
    assert!(stage_update(&full, request(folder.path(), "v0.1.0")?).is_err());
    let wrong_sum = request(folder.path(), "v0.1.0")?;
    fs::write(wrong_sum.work.join("GitVane.dmg"), b"changed")?;
    assert!(stage_update(&good, wrong_sum).is_err());
    assert!(!staged.exists());
    assert!(stage_update(&good, request(folder.path(), "v0.1.0")?).is_ok());
    assert!(staged.exists());
    Ok(())
}

type Outcome = std::result::Result<(), Box<dyn std::error::Error>>;

struct Installed {
    folder: tempfile::TempDir,
    app: PathBuf,
}

impl Installed {
    fn new(app_content: &str, staged_content: &str) -> std::io::Result<Self> {
        let folder = tempfile::tempdir()?;
        let app = folder.path().join("GitVane.app");
        let staged = folder.path().join(".GitVane.update.app");
        for (bundle, content) in [(&app, app_content), (&staged, staged_content)] {
            fs::create_dir_all(bundle)?;
            fs::write(bundle.join("content"), content)?;
        }
        let work = folder.path().join("updates");
        fs::create_dir_all(&work)?;
        let record =
            serde_json::json!({ "app": app, "version": "0.2.0", "process": 0, "starts": 0 });
        fs::write(work.join("record.json"), record.to_string())?;
        Ok(Self { folder, app })
    }

    fn start<'a>(&'a self, tag: &'a str) -> Starting<'a> {
        Starting { data: self.folder.path(), app: &self.app, tag, process: u32::MAX }
    }

    fn content(&self) -> std::io::Result<String> {
        fs::read_to_string(self.app.join("content"))
    }

    fn recorded(&self) -> bool {
        self.folder.path().join("updates/record.json").exists()
    }

    fn write_store(&self, format: u32) -> std::io::Result<()> {
        let data = self.folder.path();
        fs::write(data.join("durable.engine.redb"), "new store")?;
        fs::write(data.join("durable.engine.redb.format"), format.to_string())?;
        fs::write(data.join("updates/store-before-update.redb"), "old store")
    }
}

#[test]
fn a_crash_before_the_exchange_leaves_the_old_app_and_no_record() -> Outcome {
    let installed = Installed::new("old", "new")?;
    assert_eq!(recover_update(&installed.start("v0.1.0"))?, Startup::Continue);
    assert_eq!(installed.content()?, "old");
    assert!(!installed.recorded() && !installed.folder.path().join(".GitVane.update.app").exists());
    assert_eq!(take_notice(installed.folder.path())?, None);
    Ok(())
}

#[test]
fn the_old_app_comes_back_only_after_two_starts_without_a_window() -> Outcome {
    let installed = Installed::new("new", "old")?;
    let new = installed.start("v0.2.0");
    assert_eq!(recover_update(&new)?, Startup::Continue);
    assert!(installed.folder.path().join(".GitVane.previous.app").exists());
    assert_eq!(recover_update(&new)?, Startup::Continue);
    assert_eq!(recover_update(&new)?, Startup::Restored(installed.app.clone()));
    assert_eq!(installed.content()?, "old");
    assert_eq!(recover_update(&installed.start("v0.1.0"))?, Startup::Continue);
    assert!(!installed.recorded());
    let notice = UpdateNotice::DidNotStart { version: "0.2.0".to_owned() };
    assert_eq!(take_notice(installed.folder.path())?, Some(notice));
    Ok(())
}

#[test]
fn a_busy_store_does_not_count_and_a_start_error_puts_back_at_once() -> Outcome {
    let installed = Installed::new("new", "old")?;
    let new = installed.start("v0.2.0");
    let busy = Error::StoreBusy { operation: "open", table: "engine".to_owned() };
    for _ in 0..3 {
        assert_eq!(recover_update(&new)?, Startup::Continue);
        assert_eq!(start_failed(&new, &busy)?, Startup::Continue);
    }
    assert_eq!(installed.content()?, "new");
    let broken = Error::Validation { reason: "broken".to_owned() };
    assert_eq!(start_failed(&new, &broken)?, Startup::Restored(installed.app.clone()));
    assert_eq!(installed.content()?, "old");
    Ok(())
}

#[test]
fn a_raised_format_waits_for_a_choice_and_keeps_both_stores() -> Outcome {
    let installed = Installed::new("old", "new")?;
    fs::rename(
        installed.folder.path().join(".GitVane.update.app"),
        installed.folder.path().join(".GitVane.previous.app"),
    )?;
    installed.write_store(u32::MAX)?;
    let old = installed.start("v0.1.0");
    assert!(matches!(recover_update(&old)?, Startup::Blocked { .. }));
    try_update_again(&old)?;
    assert_eq!(installed.content()?, "new");
    try_update_again(&old)?;
    let tools = FakeTools { identifier: APP_IDENTIFIER, full_disk: false };
    go_back_to_copy(&tools, &old)?;
    let data = installed.folder.path();
    assert_eq!(fs::read_to_string(data.join("durable.engine.redb"))?, "old store");
    let kept = fs::read_dir(data)?
        .filter_map(std::result::Result::ok)
        .map(|entry| entry.path().join("durable.engine.redb"))
        .find(|path| path.exists())
        .ok_or("no backup folder")?;
    assert_eq!(fs::read_to_string(kept)?, "new store");
    assert!(!installed.recorded());
    Ok(())
}

#[test]
fn a_store_held_by_another_process_stops_going_back() -> Outcome {
    let installed = Installed::new("old", "new")?;
    let data = installed.folder.path();
    let held = Engine::open(&data.join("durable.engine.redb"), DEFAULT_COMMIT_LIMITS)?;
    fs::write(data.join("updates/store-before-update.redb"), "old store")?;
    let tools = FakeTools { identifier: APP_IDENTIFIER, full_disk: false };
    let refused = go_back_to_copy(&tools, &installed.start("v0.1.0"));
    assert!(refused.is_err_and(|error| error.to_string().contains("gv (")));
    assert!(installed.recorded());
    drop(held);
    Ok(())
}

#[tokio::test]
async fn a_cut_download_leaves_no_file() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let server = std::thread::spawn(move || -> std::io::Result<()> {
        let (mut stream, _) = listener.accept()?;
        let mut asked = [0_u8; 16];
        stream.read_exact(&mut asked)?;
        stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\ncut")
    });
    let source = ReleaseSource {
        base: format!("http://{address}"),
        hosts: vec!["127.0.0.1".to_owned()],
        https_only: false,
    };
    let folder = tempfile::tempdir()?;
    let request = request(folder.path(), "v0.1.0")?;
    let downloaded = download_update(&source, &request, &AtomicBool::new(false)).await;
    server.join().map_err(|_| "server thread failed")??;
    assert!(downloaded.is_err());
    assert!(!request.work.join("SHA256SUMS").exists());
    assert!(!request.work.join("SHA256SUMS.part").exists());
    Ok(())
}
