use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use providers::app_releases::{ReleaseSource, download_release_file};
use rustix::fs::{
    Access, CWD, FlockOperation, RenameFlags, StatVfsMountFlags, access, flock, renameat_with,
    statvfs,
};
use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use shared_errors::{AgentBusRejection, Error, Result};
use shared_types::child_environment::command;
use store::{
    APP_IDENTIFIER, AgentRunRecord, copy_durable_store, durable_store_holders,
    restore_durable_store,
};

use workspace_runtime::app_data::DATA_DIR_ENV_VAR;
use workspace_runtime::repository_lease_admin::inspect_live_run_repository_lease;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

use crate::app_update::tag_version;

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
const BACKUP_PREFIX: &str = "store-before-going-back-";
const LOCK_FILE: &str = ".GitVane.update.lock";
const DAEMON_NAME: &str = "gitvane-daemon";
const FAILED_STARTS: u32 = 2;
const NOTICE_FILE: &str = "notice.json";
pub const MAX_IMAGE_BYTES: u64 = 600 * 1024 * 1024;
const MAX_CHECKSUM_BYTES: u64 = 64 * 1024;
const PREVIOUS_EXIT_POLL: Duration = Duration::from_millis(100);
const PREVIOUS_EXIT_POLLS: u32 = 700;
const QUICK_TOOL_LIMIT: Duration = Duration::from_secs(30);
const SLOW_TOOL_LIMIT: Duration = Duration::from_secs(180);
const TOOL_POLL: Duration = Duration::from_millis(20);
const APP_EXECUTABLE: &str = "gitvane-gpui";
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
const PS: &str = "/bin/ps";

const NOT_NEWER: &str = "the update is not newer than this version";
const NO_CHECKSUM: &str = "SHA256SUMS does not list the disk image";
const WRONG_CHECKSUM: &str = "the download does not match SHA256SUMS";
const WRONG_IDENTIFIER: &str = "the downloaded app is not GitVane";
const WRONG_VERSION: &str = "the downloaded app is not the offered version";
const WRONG_PROCESSOR: &str = "the downloaded app is not made for this processor";
const TOOL_FAILED: &str = "a macOS tool failed";
const TOOL_SILENT: &str = "a macOS tool did not finish in time and was stopped";
const LOCK_UNAVAILABLE: &str = "this user cannot use the update lock, remove it to install";
const FILES_FAILED: &str = "the update files could not be changed";
const RECORD_UNREADABLE: &str = "the update record could not be read";
const ALREADY_INSTALLING: &str = "another GitVane is installing an update";
const RUNS_AT_WORK: &str =
    "agent runs are still going; let them finish or stop them, then install again";
const STORE_IN_USE: &str = "close these first, they use your GitVane data";
const NOTHING_TO_GO_BACK: &str = "there is no update to go back from";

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
    fn process_name(&self, process: u32) -> Result<String>;
}

pub struct MacTools;

fn run(tool: &mut Command, limit: Duration) -> Result<String> {
    let failed = |error| refused(&format!("{TOOL_FAILED}: {error}"));
    tool.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = tool.spawn().map_err(failed)?;
    let deadline = Instant::now() + limit;
    while child.try_wait().map_err(failed)?.is_none() {
        if Instant::now() >= deadline {
            child.kill().map_err(failed)?;
            child.wait().map_err(failed)?;
            let program = tool.get_program().to_string_lossy();
            return Err(refused(&format!("{TOOL_SILENT}: {program}")));
        }
        thread::sleep(TOOL_POLL);
    }
    let output = child.wait_with_output().map_err(failed)?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        return Err(refused(&format!("{TOOL_FAILED}: {}", detail.trim())));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

impl BundleTools for MacTools {
    fn attach(&self, image: &Path, mount: &Path) -> Result<()> {
        run(
            command(HDIUTIL)
                .args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"])
                .arg(mount)
                .arg(image),
            SLOW_TOOL_LIMIT,
        )
        .map(drop)
    }

    fn detach(&self, mount: &Path) -> Result<()> {
        run(command(HDIUTIL).arg("detach").arg(mount).arg("-force"), SLOW_TOOL_LIMIT).map(drop)
    }

    fn info(&self, app: &Path) -> Result<BundleInfo> {
        let plist = app.join("Contents/Info.plist");
        let value = |key: &str| {
            let mut extract = command(PLUTIL);
            run(extract.args(["-extract", key, "raw", "-o", "-"]).arg(&plist), QUICK_TOOL_LIMIT)
        };
        Ok(BundleInfo {
            identifier: value(IDENTIFIER_KEY)?,
            release_tag: value(RELEASE_TAG_KEY)?,
            executable: value(EXECUTABLE_KEY)?,
        })
    }

    fn verify_signature(&self, app: &Path) -> Result<()> {
        let mut verify = command(CODESIGN);
        run(verify.args(["--verify", "--deep", "--strict"]).arg(app), SLOW_TOOL_LIMIT).map(drop)
    }

    fn copy(&self, from: &Path, to: &Path) -> Result<()> {
        run(command(DITTO).arg(from).arg(to), SLOW_TOOL_LIMIT).map(drop)
    }

    fn launch(&self, app: &Path) -> Result<()> {
        let mut open = command(OPEN);
        open.arg("-n");
        if let Some(folder) = std::env::var_os(DATA_DIR_ENV_VAR) {
            let folder = std::path::absolute(folder).map_err(files)?;
            let mut variable = OsString::from(format!("{DATA_DIR_ENV_VAR}="));
            variable.push(folder);
            open.arg("--env").arg(variable);
        }
        run(open.arg(app), QUICK_TOOL_LIMIT).map(drop)
    }

    fn process_name(&self, process: u32) -> Result<String> {
        let mut list = command(PS);
        let path = run(list.args(["-o", "comm=", "-p", &process.to_string()]), QUICK_TOOL_LIMIT)?;
        Ok(path.rsplit('/').take(1).collect())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateRequest {
    pub work: PathBuf,
    pub app: PathBuf,
    pub version: String,
    pub installed_tag: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct StagedUpdate {
    pub request: UpdateRequest,
    pub staged: PathBuf,
    exchanged: bool,
}

impl Drop for StagedUpdate {
    fn drop(&mut self) {
        if self.exchanged {
            return;
        }
        let removed =
            lock_install(&self.request.app).and_then(|_alone| remove_if_present(&self.staged));
        if let Err(error) = removed {
            tracing::warn!(%error, "the next install removes the staged app");
        }
    }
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

fn lock_install(app: &Path) -> Result<File> {
    let path = sibling(app, LOCK_FILE)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)
        .map_err(|error| refused(&format!("{LOCK_UNAVAILABLE} {}: {error}", path.display())))?;
    flock(&lock, FlockOperation::NonBlockingLockExclusive)
        .map_err(|_| refused(ALREADY_INSTALLING))?;
    Ok(lock)
}

fn signal(process: u32) -> Option<Pid> {
    i32::try_from(process).ok().and_then(Pid::from_raw)
}

fn alive(process: u32) -> bool {
    signal(process).is_some_and(|process| test_kill_process(process).is_ok())
}

fn wait_for_exit(process: u32) {
    for _ in 0..PREVIOUS_EXIT_POLLS {
        if !alive(process) {
            break;
        }
        thread::sleep(PREVIOUS_EXIT_POLL);
    }
}

fn other_holders(data: &Path, process: u32) -> Result<Vec<u32>> {
    let mut holders = durable_store_holders(data)?;
    holders.retain(|holder| *holder != process);
    Ok(holders)
}

fn running_name(tools: &dyn BundleTools, process: u32) -> Result<Option<String>> {
    match tools.process_name(process) {
        Ok(name) => Ok(Some(name)),
        Err(_) if !alive(process) => Ok(None),
        Err(error) => Err(error),
    }
}

fn described(name: &str, process: u32) -> String {
    format!("{name} ({process})")
}

pub fn store_holders(tools: &dyn BundleTools, data: &Path, process: u32) -> Result<String> {
    let mut names = Vec::new();
    for holder in other_holders(data, process)? {
        if let Some(name) = running_name(tools, holder)? {
            names.push(described(&name, holder));
        }
    }
    Ok(names.join(", "))
}

fn worker_lives(record: &AgentRunRecord) -> Result<bool> {
    let common = Path::new(&record.run.repository_id);
    if !common.try_exists().map_err(files)? {
        return Ok(false);
    }
    let root = git_engine::discover_repository_root(common, false)?;
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&root)?;
    scope.grant_repository_identity(identity, &root, GrantSource::HostConfiguration)?;
    let admission = Arc::new(scope.admit(&root)?);
    Ok(inspect_live_run_repository_lease(scope, admission, record.run.run_id)?.is_some())
}

pub fn require_no_runs(data: &Path) -> Result<()> {
    let mut names = Vec::new();
    for record in store::open_peer_sql_store(data)?.agent_runs_at_work()? {
        if !worker_lives(&record)? {
            continue;
        }
        let repository =
            record.source_worktree_path.as_ref().map_or(&record.run.repository_id, |path| path);
        let name = match record.run.display_name.or(record.run.ticket_ref) {
            Some(name) => name,
            None => record.run.run_id.to_hex(),
        };
        names.push(format!("{name} in {repository}"));
    }
    match names.is_empty() {
        true => Ok(()),
        false => Err(refused(&format!("{RUNS_AT_WORK}: {}", names.join(", ")))),
    }
}

pub fn require_no_other_program(tools: &dyn BundleTools, data: &Path, process: u32) -> Result<()> {
    let mut names = Vec::new();
    for holder in other_holders(data, process)? {
        if let Some(name) = running_name(tools, holder)?.filter(|name| name != DAEMON_NAME) {
            names.push(described(&name, holder));
        }
    }
    match names.is_empty() {
        true => Ok(()),
        false => Err(refused(&format!("{STORE_IN_USE}: {}", names.join(", ")))),
    }
}

fn require_store_free(tools: &dyn BundleTools, data: &Path, process: u32) -> Result<()> {
    let holders = other_holders(data, process)?;
    if holders.is_empty() {
        return Ok(());
    }
    let mut names = Vec::new();
    for holder in holders {
        let Some(name) = running_name(tools, holder)? else {
            continue;
        };
        match signal(holder) {
            Some(daemon) if name == DAEMON_NAME => {
                kill_process(daemon, Signal::USR1).map_err(|error| files(error.into()))?;
                wait_for_exit(holder);
            }
            Some(_) | None => {}
        }
        if other_holders(data, process)?.contains(&holder) {
            names.push(described(&name, holder));
        }
    }
    match names.is_empty() {
        true => Ok(()),
        false => Err(refused(&format!("{STORE_IN_USE}: {}", names.join(", ")))),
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
    let copied = copy_from_image(tools, &request);
    remove_if_present(&request.work.join(DISK_IMAGE))?;
    let staged = sibling(&request.app, STAGED_APP)?;
    let update = StagedUpdate { request, staged, exchanged: false };
    copied.map(|()| update)
}

fn copy_from_image(tools: &dyn BundleTools, request: &UpdateRequest) -> Result<()> {
    request.require_newer()?;
    require_checksum(&request.work)?;
    let _alone = lock_install(&request.app)?;
    let staged = sibling(&request.app, STAGED_APP)?;
    let mount = request.work.join(MOUNT_DIRECTORY);
    if mount.join(IMAGE_APP).try_exists().map_err(files)? {
        tools.detach(&mount)?;
    }
    fs::create_dir_all(&mount).map_err(files)?;
    tools.attach(&request.work.join(DISK_IMAGE), &mount)?;
    let image_app = mount.join(IMAGE_APP);
    let copied = require_bundle(tools, &image_app, request)
        .and_then(|()| remove_if_present(&staged))
        .and_then(|()| tools.copy(&image_app, &staged))
        .and_then(|()| require_bundle(tools, &staged, request));
    let detached = tools.detach(&mount);
    copied.and(detached)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct UpdateRecord {
    app: PathBuf,
    version: String,
    process: u32,
    starts: u32,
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

pub fn swap_update(
    tools: &dyn BundleTools,
    data: &Path,
    mut update: StagedUpdate,
    process: u32,
) -> Result<()> {
    let UpdateRequest { work, app, version, .. } = &update.request;
    let _alone = lock_install(app)?;
    update.request.require_newer()?;
    require_bundle(tools, &update.staged, &update.request)?;
    require_no_runs(data)?;
    require_store_free(tools, data, process)?;
    let previous = sibling(app, PREVIOUS_APP)?;
    let store_copy = work.join(STORE_COPY);
    remove_if_present(&store_copy)?;
    let record = UpdateRecord { app: app.clone(), version: version.clone(), process, starts: 0 };
    let exchanged = copy_durable_store(data, &store_copy)
        .and_then(|()| remove_if_present(&previous))
        .and_then(|()| write_json(work, RECORD_FILE, &record))
        .and_then(|()| exchange(&update.staged, app));
    if let Err(error) = exchanged {
        remove_if_present(&work.join(RECORD_FILE))?;
        remove_if_present(&store_copy)?;
        return Err(error);
    }
    update.exchanged = true;
    if let Err(error) = fs::rename(&update.staged, previous) {
        tracing::warn!(%error, "the next start moves the previous app aside");
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Startup {
    Continue,
    AlreadyStarting,
    Busy,
    Restored(PathBuf),
    Blocked { copied: Option<SystemTime> },
}

pub struct Starting<'a> {
    pub tools: &'a dyn BundleTools,
    pub data: &'a Path,
    pub app: &'a Path,
    pub tag: &'a str,
    pub process: u32,
}

impl Starting<'_> {
    fn work(&self) -> PathBuf {
        self.data.join(UPDATES_DIRECTORY)
    }

    fn record(&self) -> Result<Option<UpdateRecord>> {
        let record = read_json::<UpdateRecord>(&self.work(), RECORD_FILE)?;
        Ok(record.filter(|record| record.app == self.app))
    }

    fn runs(&self, record: &UpdateRecord) -> bool {
        self.tag == format!("v{}", record.version)
    }

    fn save(&self, record: &UpdateRecord) -> Result<()> {
        write_json(&self.work(), RECORD_FILE, record)
    }

    fn forget(&self) -> Result<()> {
        remove_if_present(&self.work().join(RECORD_FILE))
    }

    fn put_back(&self) -> Result<Startup> {
        exchange(&sibling(self.app, PREVIOUS_APP)?, self.app)?;
        Ok(Startup::Restored(self.app.to_path_buf()))
    }

    fn copied(&self) -> Result<Option<SystemTime>> {
        match fs::metadata(self.work().join(STORE_COPY)) {
            Ok(found) => found.modified().map(Some).map_err(files),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(files(error)),
        }
    }

    fn place(&self, record: &UpdateRecord, new_version: bool) -> Result<()> {
        if self.runs_at(record, self.app)? == new_version {
            return Ok(());
        }
        exchange(&sibling(self.app, PREVIOUS_APP)?, self.app)
    }

    fn runs_at(&self, record: &UpdateRecord, app: &Path) -> Result<bool> {
        Ok(self.tools.info(app)?.release_tag == format!("v{}", record.version))
    }

    fn still_starting(&self, process: u32) -> bool {
        process != self.process
            && alive(process)
            && self.tools.process_name(process).is_ok_and(|name| name == APP_EXECUTABLE)
    }
}

pub fn recover_update(start: &Starting<'_>) -> Result<Startup> {
    let Some(mut record) = start.record()?.filter(|record| start.runs(record)) else {
        return Ok(Startup::Continue);
    };
    let staged = sibling(start.app, STAGED_APP)?;
    let previous = sibling(start.app, PREVIOUS_APP)?;
    if staged.try_exists().map_err(files)? && !previous.try_exists().map_err(files)? {
        fs::rename(&staged, &previous).map_err(files)?;
    }
    if record.starts == 0 {
        wait_for_exit(record.process);
    }
    if start.still_starting(record.process) {
        return Ok(Startup::AlreadyStarting);
    }
    if record.starts >= FAILED_STARTS {
        return start.put_back();
    }
    record.starts += 1;
    record.process = start.process;
    start.save(&record)?;
    Ok(Startup::Continue)
}

fn busy(error: &Error) -> bool {
    matches!(
        error,
        Error::StoreBusy { .. }
            | Error::StoreHeldByOtherVersion { .. }
            | Error::AgentBus { reason: AgentBusRejection::GuiOwnerBusy }
    )
}

pub fn start_failed(start: &Starting<'_>, error: &Error) -> Result<Startup> {
    let Some(mut record) = start.record()? else {
        return Ok(Startup::Continue);
    };
    if !start.runs(&record) {
        if !matches!(error, Error::Migration { .. }) {
            return Ok(Startup::Continue);
        }
        return Ok(Startup::Blocked { copied: start.copied()? });
    }
    if record.process != start.process {
        return Ok(Startup::Continue);
    }
    if busy(error) {
        record.starts = record.starts.saturating_sub(1);
        record.process = 0;
        start.save(&record)?;
        return Ok(Startup::Busy);
    }
    record.starts = FAILED_STARTS;
    start.save(&record)?;
    start.put_back()
}

pub fn store_opened(start: &Starting<'_>) -> Result<()> {
    let Some(record) = start.record()?.filter(|record| !start.runs(record)) else {
        return Ok(());
    };
    remove_if_present(&sibling(start.app, STAGED_APP)?)?;
    if record.starts > 0 {
        let notice = UpdateNotice::DidNotStart { version: record.version };
        write_json(&start.work(), NOTICE_FILE, &notice)?;
    }
    start.forget()
}

pub fn try_update_again(start: &Starting<'_>) -> Result<()> {
    let mut record = start.record()?.ok_or_else(|| refused(NOTHING_TO_GO_BACK))?;
    record.starts = 0;
    record.process = start.process;
    start.save(&record)?;
    start.place(&record, true)
}

pub fn set_aside_folder(data: &Path) -> Result<PathBuf> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_| refused(FILES_FAILED))?;
    Ok(data.join(format!("{BACKUP_PREFIX}{}", now.as_secs())))
}

pub fn go_back_to_copy(start: &Starting<'_>, set_aside: &Path) -> Result<()> {
    let record = start.record()?.ok_or_else(|| refused(NOTHING_TO_GO_BACK))?;
    require_store_free(start.tools, start.data, start.process)?;
    restore_durable_store(start.data, &start.work().join(STORE_COPY), set_aside)?;
    start.place(&record, false)?;
    start.forget()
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
