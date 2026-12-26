use std::fs::{self, File};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::Duration;

use providers::app_releases::{ReleaseSource, download_release_file};
use rustix::fs::{Access, CWD, RenameFlags, StatVfsMountFlags, access, renameat_with, statvfs};
use rustix::process::{Pid, test_kill_process};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::{Error, Result};
use shared_types::child_environment::command;
use store::{DURABLE_FORMAT, copy_durable_store, restore_durable_store};

use crate::app_update::tag_version;

pub const APP_IDENTIFIER: &str = "dev.gitvane.app";
pub const UPDATES_DIRECTORY: &str = "updates";
const DISK_IMAGE: &str = "GitVane.dmg";
const CHECKSUMS: &str = "SHA256SUMS";
const IMAGE_APP: &str = "GitVane.app";
const STAGED_APP: &str = ".GitVane.update.app";
const PREVIOUS_APP: &str = ".GitVane.previous.app";
const MOUNT_DIRECTORY: &str = "mount";
const STORE_COPY: &str = "store-before-update.redb";
const RECORD_FILE: &str = "record.json";
const RECORD_STAGING: &str = "record.json.new";
const NOTICE_FILE: &str = "notice.json";
const MAX_IMAGE_BYTES: u64 = 600 * 1024 * 1024;
const MAX_CHECKSUM_BYTES: u64 = 64 * 1024;
const PREVIOUS_EXIT_POLL: Duration = Duration::from_millis(100);
const PREVIOUS_EXIT_POLLS: u32 = 150;
const TRANSLOCATED: &str = "AppTranslocation";
const RELEASE_TAG_KEY: &str = "GitVaneReleaseTag";
const IDENTIFIER_KEY: &str = "CFBundleIdentifier";
const EXECUTABLE_KEY: &str = "CFBundleExecutable";
const MACH_64_MAGIC: [u8; 4] = [0xcf, 0xfa, 0xed, 0xfe];
const CPU_ARM64: u32 = 0x0100_000c;
const CPU_X86_64: u32 = 0x0100_0007;
const HDIUTIL: &str = "/usr/bin/hdiutil";
const CODESIGN: &str = "/usr/bin/codesign";
const PLUTIL: &str = "/usr/bin/plutil";
const DITTO: &str = "/usr/bin/ditto";
const OPEN: &str = "/usr/bin/open";

const NOT_NEWER: &str = "the update is not newer than this version";
const NO_CHECKSUM: &str = "SHA256SUMS does not list the disk image";
const WRONG_CHECKSUM: &str = "the download does not match SHA256SUMS";
const WRONG_IDENTIFIER: &str = "the downloaded app is not GitVane";
const WRONG_VERSION: &str = "the downloaded app is not the offered version";
const WRONG_PROCESSOR: &str = "the downloaded app is not made for this processor";
const TOOL_FAILED: &str = "a macOS tool failed";
const FILES_FAILED: &str = "the update files could not be changed";
const RECORD_UNREADABLE: &str = "the update record could not be read";

fn refused(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn files(error: std::io::Error) -> Error {
    refused(&format!("{FILES_FAILED}: {error}"))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallBlock {
    NotABundle,
    Translocated,
    ReadOnlyVolume,
    NotWritable,
}

pub fn install_place(executable: &Path) -> std::result::Result<PathBuf, InstallBlock> {
    let app = executable
        .ancestors()
        .nth(3)
        .filter(|app| app.extension().is_some_and(|extension| extension == "app"))
        .ok_or(InstallBlock::NotABundle)?;
    if app.components().any(|part| part.as_os_str() == TRANSLOCATED) {
        return Err(InstallBlock::Translocated);
    }
    let volume = statvfs(app).map_err(|_| InstallBlock::NotWritable)?;
    if volume.f_flag.contains(StatVfsMountFlags::RDONLY) {
        return Err(InstallBlock::ReadOnlyVolume);
    }
    let folder = app.parent().ok_or(InstallBlock::NotABundle)?;
    for place in [folder, app] {
        access(place, Access::WRITE_OK).map_err(|_| InstallBlock::NotWritable)?;
    }
    Ok(app.to_path_buf())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleInfo {
    pub identifier: String,
    pub release_tag: String,
    pub executable: String,
}

pub trait BundleTools: Send + Sync {
    fn attach(&self, image: &Path, mount: &Path) -> Result<()>;
    fn detach(&self, mount: &Path) -> Result<()>;
    fn info(&self, app: &Path) -> Result<BundleInfo>;
    fn verify_signature(&self, app: &Path) -> Result<()>;
    fn copy(&self, from: &Path, to: &Path) -> Result<()>;
    fn launch(&self, app: &Path) -> Result<()>;
}

pub struct MacTools;

fn run(tool: &mut Command) -> Result<String> {
    let output = tool.output().map_err(|error| refused(&format!("{TOOL_FAILED}: {error}")))?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        return Err(refused(&format!("{TOOL_FAILED}: {}", detail.trim())));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

impl BundleTools for MacTools {
    fn attach(&self, image: &Path, mount: &Path) -> Result<()> {
        run(command(HDIUTIL)
            .args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"])
            .arg(mount)
            .arg(image))
        .map(drop)
    }

    fn detach(&self, mount: &Path) -> Result<()> {
        run(command(HDIUTIL).arg("detach").arg(mount).arg("-force")).map(drop)
    }

    fn info(&self, app: &Path) -> Result<BundleInfo> {
        let plist = app.join("Contents/Info.plist");
        let value =
            |key: &str| run(command(PLUTIL).args(["-extract", key, "raw", "-o", "-"]).arg(&plist));
        Ok(BundleInfo {
            identifier: value(IDENTIFIER_KEY)?,
            release_tag: value(RELEASE_TAG_KEY)?,
            executable: value(EXECUTABLE_KEY)?,
        })
    }

    fn verify_signature(&self, app: &Path) -> Result<()> {
        run(command(CODESIGN).args(["--verify", "--deep", "--strict"]).arg(app)).map(drop)
    }

    fn copy(&self, from: &Path, to: &Path) -> Result<()> {
        run(command(DITTO).arg(from).arg(to)).map(drop)
    }

    fn launch(&self, app: &Path) -> Result<()> {
        run(command(OPEN).arg("-n").arg(app)).map(drop)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateRequest {
    pub work: PathBuf,
    pub app: PathBuf,
    pub version: String,
    pub installed_tag: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedUpdate {
    pub request: UpdateRequest,
    pub staged: PathBuf,
}

impl UpdateRequest {
    fn tag(&self) -> String {
        format!("v{}", self.version)
    }

    fn require_newer(&self) -> Result<()> {
        let offered = Version::parse(&self.version).map_err(|_| refused(NOT_NEWER))?;
        match tag_version(&self.installed_tag) {
            Some(installed) if offered > installed => Ok(()),
            Some(_) | None => Err(refused(NOT_NEWER)),
        }
    }
}

fn sibling(app: &Path, name: &str) -> Result<PathBuf> {
    Ok(app.parent().ok_or_else(|| refused(FILES_FAILED))?.join(name))
}

fn remove_if_present(path: &Path) -> Result<()> {
    let removed = match fs::symlink_metadata(path) {
        Ok(found) if found.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(error) => Err(error),
    };
    match removed {
        Err(error) if error.kind() != ErrorKind::NotFound => Err(files(error)),
        _ => Ok(()),
    }
}

pub async fn download_update(
    source: &ReleaseSource,
    request: &UpdateRequest,
    cancelled: &AtomicBool,
) -> Result<()> {
    request.require_newer()?;
    fs::create_dir_all(&request.work).map_err(files)?;
    let tag = request.tag();
    for (name, limit) in [(CHECKSUMS, MAX_CHECKSUM_BYTES), (DISK_IMAGE, MAX_IMAGE_BYTES)] {
        let destination = request.work.join(name);
        remove_if_present(&destination)?;
        download_release_file(source, &tag, name, &destination, limit, cancelled).await?;
    }
    Ok(())
}

fn release_checksums(work: &Path) -> Result<String> {
    fs::read_to_string(work.join(CHECKSUMS)).map_err(files)
}

fn require_checksum(work: &Path) -> Result<()> {
    let sums = release_checksums(work)?;
    let expected = sums
        .lines()
        .filter_map(|line| line.split_once(char::is_whitespace))
        .find(|(_, name)| name.trim_start_matches([' ', '*']) == DISK_IMAGE)
        .map(|(digest, _)| digest.to_ascii_lowercase())
        .ok_or_else(|| refused(NO_CHECKSUM))?;
    let mut image = File::open(work.join(DISK_IMAGE)).map_err(files)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut image, &mut hasher).map_err(files)?;
    let actual: String = hasher.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    match actual == expected {
        true => Ok(()),
        false => Err(refused(WRONG_CHECKSUM)),
    }
}

fn current_processor() -> Option<u32> {
    match std::env::consts::ARCH {
        "aarch64" => Some(CPU_ARM64),
        "x86_64" => Some(CPU_X86_64),
        _ => None,
    }
}

fn require_processor(executable: &Path) -> Result<()> {
    let mut header = [0_u8; 8];
    File::open(executable).and_then(|mut file| file.read_exact(&mut header)).map_err(files)?;
    let [m0, m1, m2, m3, c0, c1, c2, c3] = header;
    let runs = [m0, m1, m2, m3] == MACH_64_MAGIC
        && current_processor() == Some(u32::from_le_bytes([c0, c1, c2, c3]));
    match runs {
        true => Ok(()),
        false => Err(refused(WRONG_PROCESSOR)),
    }
}

fn require_bundle(tools: &dyn BundleTools, app: &Path, request: &UpdateRequest) -> Result<()> {
    let info = tools.info(app)?;
    if info.identifier != APP_IDENTIFIER {
        return Err(refused(WRONG_IDENTIFIER));
    }
    if info.release_tag != request.tag() {
        return Err(refused(WRONG_VERSION));
    }
    tools.verify_signature(app)?;
    let executable = Path::new(&info.executable);
    if executable.file_name() != Some(executable.as_os_str()) {
        return Err(refused(WRONG_IDENTIFIER));
    }
    require_processor(&app.join("Contents/MacOS").join(executable))
}

pub fn stage_update(tools: &dyn BundleTools, request: UpdateRequest) -> Result<StagedUpdate> {
    request.require_newer()?;
    require_checksum(&request.work)?;
    let staged = sibling(&request.app, STAGED_APP)?;
    let mount = request.work.join(MOUNT_DIRECTORY);
    fs::create_dir_all(&mount).map_err(files)?;
    tools.attach(&request.work.join(DISK_IMAGE), &mount)?;
    let image_app = mount.join(IMAGE_APP);
    let copied = require_bundle(tools, &image_app, &request)
        .and_then(|()| remove_if_present(&staged))
        .and_then(|()| tools.copy(&image_app, &staged))
        .and_then(|()| require_bundle(tools, &staged, &request));
    let detached = tools.detach(&mount);
    if let Err(error) = copied {
        remove_if_present(&staged)?;
        return Err(error);
    }
    detached?;
    remove_if_present(&request.work.join(DISK_IMAGE))?;
    Ok(StagedUpdate { request, staged })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct UpdateRecord {
    app: PathBuf,
    version: String,
    store_format: u32,
    waits_for: u32,
    launching: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpdateNotice {
    DidNotStart { version: String },
    NotInstalled { detail: String },
}

fn write_json(work: &Path, name: &str, value: &impl Serialize) -> Result<()> {
    fs::create_dir_all(work).map_err(files)?;
    let bytes = serde_json::to_vec(value).map_err(|_| refused(RECORD_UNREADABLE))?;
    let staging = work.join(RECORD_STAGING);
    fs::write(&staging, bytes).map_err(files)?;
    File::open(&staging).and_then(|file| file.sync_all()).map_err(files)?;
    fs::rename(staging, work.join(name)).map_err(files)
}

fn read_json<T: serde::de::DeserializeOwned>(work: &Path, name: &str) -> Result<Option<T>> {
    match fs::read(work.join(name)) {
        Ok(bytes) => {
            serde_json::from_slice(&bytes).map(Some).map_err(|_| refused(RECORD_UNREADABLE))
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(files(error)),
    }
}

fn exchange(one: &Path, other: &Path) -> Result<()> {
    renameat_with(CWD, one, CWD, other, RenameFlags::EXCHANGE).map_err(|error| files(error.into()))
}

pub fn swap_update(data: &Path, update: &StagedUpdate, process: u32) -> Result<()> {
    let UpdateRequest { work, app, version, .. } = &update.request;
    update.request.require_newer()?;
    let previous = sibling(app, PREVIOUS_APP)?;
    let store_copy = work.join(STORE_COPY);
    remove_if_present(&store_copy)?;
    copy_durable_store(data, &store_copy)?;
    remove_if_present(&previous)?;
    let record = UpdateRecord {
        app: app.clone(),
        version: version.clone(),
        store_format: DURABLE_FORMAT,
        waits_for: process,
        launching: None,
    };
    write_json(work, RECORD_FILE, &record)?;
    if let Err(error) = exchange(&update.staged, app) {
        remove_if_present(&work.join(RECORD_FILE))?;
        return Err(error);
    }
    fs::rename(&update.staged, previous).map_err(files)
}

fn alive(process: u32) -> bool {
    i32::try_from(process)
        .ok()
        .and_then(Pid::from_raw)
        .is_some_and(|process| test_kill_process(process).is_ok())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Startup {
    Continue,
    Restored(PathBuf),
}

pub struct Starting<'a> {
    pub data: &'a Path,
    pub app: &'a Path,
    pub tag: &'a str,
    pub process: u32,
}

pub fn recover_update(start: &Starting<'_>) -> Result<Startup> {
    let work = start.data.join(UPDATES_DIRECTORY);
    let Some(mut record) = read_json::<UpdateRecord>(&work, RECORD_FILE)? else {
        return Ok(Startup::Continue);
    };
    if record.app != start.app {
        return Ok(Startup::Continue);
    }
    let staged = sibling(start.app, STAGED_APP)?;
    let previous = sibling(start.app, PREVIOUS_APP)?;
    if start.tag != format!("v{}", record.version) {
        remove_if_present(&staged)?;
        remove_if_present(&work.join(RECORD_FILE))?;
        return Ok(Startup::Continue);
    }
    if staged.exists() && !previous.exists() {
        fs::rename(&staged, &previous).map_err(files)?;
    }
    match record.launching {
        Some(process) if alive(process) => Ok(Startup::Continue),
        Some(_) => {
            exchange(&previous, start.app)?;
            remove_if_present(&previous)?;
            if record.store_format < DURABLE_FORMAT {
                restore_durable_store(start.data, &work.join(STORE_COPY))?;
            }
            let notice = UpdateNotice::DidNotStart { version: record.version };
            write_json(&work, NOTICE_FILE, &notice)?;
            remove_if_present(&work.join(RECORD_FILE))?;
            Ok(Startup::Restored(start.app.to_path_buf()))
        }
        None => {
            for _ in 0..PREVIOUS_EXIT_POLLS {
                if !alive(record.waits_for) {
                    break;
                }
                thread::sleep(PREVIOUS_EXIT_POLL);
            }
            record.launching = Some(start.process);
            write_json(&work, RECORD_FILE, &record)?;
            Ok(Startup::Continue)
        }
    }
}

pub fn confirm_update(data: &Path, tag: &str) -> Result<()> {
    let work = data.join(UPDATES_DIRECTORY);
    match read_json::<UpdateRecord>(&work, RECORD_FILE)? {
        Some(record) if tag == format!("v{}", record.version) => {
            remove_if_present(&work.join(RECORD_FILE))
        }
        Some(_) | None => Ok(()),
    }
}

pub fn keep_notice(data: &Path, notice: &UpdateNotice) -> Result<()> {
    write_json(&data.join(UPDATES_DIRECTORY), NOTICE_FILE, notice)
}

pub fn take_notice(data: &Path) -> Result<Option<UpdateNotice>> {
    let work = data.join(UPDATES_DIRECTORY);
    let notice = read_json(&work, NOTICE_FILE)?;
    remove_if_present(&work.join(NOTICE_FILE))?;
    Ok(notice)
}
