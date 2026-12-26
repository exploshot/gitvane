use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use gitvane_core::app_install::{
    APP_IDENTIFIER, BundleInfo, BundleTools, Starting, Startup, UpdateRequest, download_update,
    recover_update, stage_update,
};
use providers::app_releases::ReleaseSource;
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};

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

#[test]
fn a_start_after_a_crash_finishes_the_swap_then_restores_the_old_app()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let folder = tempfile::tempdir()?;
    let app = folder.path().join("GitVane.app");
    let staged = folder.path().join(".GitVane.update.app");
    for (bundle, content) in [(&app, "new"), (&staged, "old")] {
        fs::create_dir_all(bundle)?;
        fs::write(bundle.join("content"), content)?;
    }
    let work = folder.path().join("updates");
    fs::create_dir_all(&work)?;
    let record = serde_json::json!({
        "app": app, "version": "0.2.0", "store_format": u32::MAX, "waits_for": 0, "launching": null
    });
    fs::write(work.join("record.json"), record.to_string())?;
    let start = |process| Starting { data: folder.path(), app: &app, tag: "v0.2.0", process };
    assert_eq!(recover_update(&start(u32::MAX))?, Startup::Continue);
    assert!(folder.path().join(".GitVane.previous.app").exists() && !staged.exists());
    assert_eq!(recover_update(&start(1))?, Startup::Restored(app.clone()));
    assert_eq!(fs::read_to_string(app.join("content"))?, "old");
    Ok(())
}

#[tokio::test]
async fn a_cut_download_leaves_no_file() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = listener.local_addr()?;
    let server = std::thread::spawn(move || -> std::io::Result<()> {
        let (mut stream, _) = listener.accept()?;
        let mut asked = [0_u8; 1024];
        stream.read(&mut asked)?;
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
