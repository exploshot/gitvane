use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use agents::{LeaseService, SystemLeaseClock};
use gitvane_core::app_install::{
    BundleInfo, BundleTools, MAX_IMAGE_BYTES, Starting, Startup, UpdateNotice, UpdateRequest,
    confirm_update, download_update, go_back_to_copy, recover_update, set_aside_folder,
    stage_update, start_failed, store_opened, swap_update, take_notice, try_update_again,
};
use providers::app_releases::ReleaseSource;
use sha2::{Digest, Sha256};
use shared_errors::{AgentBusRejection, Error, Result};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunStep, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    RunStepKind, RunStepState, WorktreeDisposition,
};
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine};
use store::{APP_IDENTIFIER, AgentRunRecord, open_app_sql_store};
use workspace_runtime::lease_gate::LeaseMutationAdmission;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const IMAGE: &[u8] = b"image";

struct FakeTools {
    identifier: &'static str,
    full_disk: bool,
    process: &'static str,
}

const GOOD: FakeTools = FakeTools { identifier: APP_IDENTIFIER, full_disk: false, process: "gv" };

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

    fn info(&self, app: &Path) -> Result<BundleInfo> {
        let content = app.join("content");
        let old = content.exists() && fs::read_to_string(content).map_err(failed)? == "old";
        Ok(BundleInfo {
            identifier: self.identifier.to_owned(),
            release_tag: if old { "v0.1.0" } else { "v0.2.0" }.to_owned(),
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
        Ok(self.process.to_owned())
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
fn only_a_matching_newer_gitvane_is_staged() -> Outcome {
    let folder = tempfile::tempdir()?;
    let staged = folder.path().join(".GitVane.update.app");
    let foreign = FakeTools { identifier: "dev.other.app", ..GOOD };
    let full = FakeTools { full_disk: true, ..GOOD };
    assert!(stage_update(&GOOD, request(folder.path(), "v0.3.0")?).is_err());
    assert!(stage_update(&foreign, request(folder.path(), "v0.1.0")?).is_err());
    assert!(stage_update(&full, request(folder.path(), "v0.1.0")?).is_err());
    let wrong_sum = request(folder.path(), "v0.1.0")?;
    fs::write(wrong_sum.work.join("GitVane.dmg"), b"changed")?;
    assert!(stage_update(&GOOD, wrong_sum).is_err());
    assert!(!staged.exists());
    assert!(!folder.path().join("updates/GitVane.dmg").exists());
    let ready = stage_update(&GOOD, request(folder.path(), "v0.1.0")?)?;
    assert!(staged.exists());
    drop(ready);
    assert!(!staged.exists());
    Ok(())
}

type Outcome = std::result::Result<(), Box<dyn std::error::Error>>;

struct Installed {
    folder: tempfile::TempDir,
    app: PathBuf,
    tools: FakeTools,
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
        fs::create_dir_all(folder.path().join("updates"))?;
        let installed = Self { folder, app, tools: GOOD };
        installed.record(0, 0)?;
        Ok(installed)
    }

    fn record(&self, process: u32, starts: u32) -> std::io::Result<()> {
        let record = serde_json::json!(
            { "app": self.app, "version": "0.2.0", "process": process, "starts": starts }
        );
        fs::write(self.folder.path().join("updates/record.json"), record.to_string())
    }

    fn start<'a>(&'a self, tag: &'a str) -> Starting<'a> {
        let data = self.folder.path();
        Starting { tools: &self.tools, data, app: &self.app, tag, process: u32::MAX }
    }

    fn content(&self) -> std::io::Result<String> {
        fs::read_to_string(self.app.join("content"))
    }

    fn has(&self, name: &str) -> bool {
        self.folder.path().join(name).exists()
    }

    fn move_aside(&self) -> std::io::Result<()> {
        let data = self.folder.path();
        fs::rename(data.join(".GitVane.update.app"), data.join(".GitVane.previous.app"))
    }
}

const RECORD: &str = "updates/record.json";

fn migrated() -> Error {
    Error::Migration { version_found: 2, version_expected: 1 }
}

#[test]
fn the_record_survives_until_the_old_store_has_opened() -> Outcome {
    let installed = Installed::new("old", "new")?;
    let old = installed.start("v0.1.0");
    assert_eq!(recover_update(&old)?, Startup::Continue);
    assert!(installed.has(RECORD));
    store_opened(&old)?;
    assert!(!installed.has(RECORD) && !installed.has(".GitVane.update.app"));
    assert_eq!(installed.content()?, "old");
    assert_eq!(take_notice(installed.folder.path())?, None);
    Ok(())
}

#[test]
fn a_crash_after_moving_the_old_app_aside_keeps_the_new_one() -> Outcome {
    let installed = Installed::new("new", "old")?;
    installed.move_aside()?;
    assert_eq!(recover_update(&installed.start("v0.2.0"))?, Startup::Continue);
    assert_eq!(installed.content()?, "new");
    assert!(installed.has(RECORD) && installed.has(".GitVane.previous.app"));
    Ok(())
}

#[test]
fn the_old_app_comes_back_only_after_two_starts_without_a_window() -> Outcome {
    let installed = Installed::new("new", "old")?;
    let new = installed.start("v0.2.0");
    assert_eq!(recover_update(&new)?, Startup::Continue);
    assert!(installed.has(".GitVane.previous.app"));
    assert_eq!(recover_update(&new)?, Startup::Continue);
    assert_eq!(recover_update(&new)?, Startup::Restored(installed.app.clone()));
    assert_eq!(installed.content()?, "old");
    store_opened(&installed.start("v0.1.0"))?;
    let notice = UpdateNotice::DidNotStart { version: "0.2.0".to_owned() };
    assert_eq!(take_notice(installed.folder.path())?, Some(notice));
    Ok(())
}

#[test]
fn nothing_is_put_back_while_the_recorded_app_lives() -> Outcome {
    let mut installed = Installed::new("new", "old")?;
    installed.tools.process = "gitvane-gpui";
    installed.record(std::process::id(), 2)?;
    let new = installed.start("v0.2.0");
    assert_eq!(recover_update(&new)?, Startup::AlreadyStarting);
    assert_eq!(start_failed(&new, &migrated())?, Startup::Continue);
    assert_eq!(installed.content()?, "new");
    Ok(())
}

#[test]
fn a_busy_start_does_not_count() -> Outcome {
    let installed = Installed::new("new", "old")?;
    let new = installed.start("v0.2.0");
    let busy = [
        Error::StoreBusy { operation: "open", table: "engine".to_owned() },
        Error::AgentBus { reason: AgentBusRejection::GuiOwnerBusy },
    ];
    for error in busy.iter().chain(&busy) {
        assert_eq!(recover_update(&new)?, Startup::Continue);
        assert_eq!(start_failed(&new, error)?, Startup::Busy);
    }
    assert_eq!(installed.content()?, "new");
    Ok(())
}

#[test]
fn a_new_version_failing_after_its_migration_leaves_a_way_back() -> Outcome {
    let installed = Installed::new("new", "old")?;
    let new = installed.start("v0.2.0");
    assert_eq!(recover_update(&new)?, Startup::Continue);
    assert_eq!(start_failed(&new, &migrated())?, Startup::Restored(installed.app.clone()));
    let old = installed.start("v0.1.0");
    assert_eq!(recover_update(&old)?, Startup::Continue);
    fs::write(installed.folder.path().join("updates/store-before-update.redb"), "old store")?;
    assert!(matches!(start_failed(&old, &migrated())?, Startup::Blocked { .. }));
    assert!(installed.has(RECORD));
    Ok(())
}

#[test]
fn going_back_keeps_both_stores_and_the_new_version_stays_available() -> Outcome {
    let installed = Installed::new("old", "new")?;
    installed.move_aside()?;
    let data = installed.folder.path();
    fs::write(data.join("durable.engine.redb"), "new store")?;
    fs::write(data.join("updates/store-before-update.redb"), "old store")?;
    let old = installed.start("v0.1.0");
    try_update_again(&old)?;
    try_update_again(&old)?;
    assert_eq!(installed.content()?, "new");
    let record_before = fs::read(data.join("updates/record.json"))?;
    let set_aside = set_aside_folder(data)?;
    fs::create_dir_all(&set_aside)?;
    let cut_off = set_aside.join("durable.engine.redb");
    fs::hard_link(data.join("durable.engine.redb"), cut_off)?;
    go_back_to_copy(&old, &set_aside)?;
    assert_eq!(fs::read_to_string(data.join("durable.engine.redb"))?, "old store");
    assert_eq!(fs::read_to_string(set_aside.join("durable.engine.redb"))?, "new store");
    assert_eq!(installed.content()?, "old");
    assert!(!installed.has(RECORD));
    fs::write(data.join("updates/store-before-update.redb"), "old store")?;
    fs::write(data.join("updates/record.json"), record_before)?;
    fs::write(data.join("durable.engine.redb"), "migrated store")?;
    go_back_to_copy(&old, &set_aside)?;
    let later = set_aside.join("later/durable.engine.redb");
    assert_eq!(fs::read_to_string(later)?, "migrated store");
    assert_eq!(fs::read_to_string(set_aside.join("durable.engine.redb"))?, "new store");
    Ok(())
}

#[test]
fn a_store_held_by_another_process_stops_going_back() -> Outcome {
    let installed = Installed::new("old", "new")?;
    let data = installed.folder.path();
    let held = Engine::open(&data.join("durable.engine.redb"), DEFAULT_COMMIT_LIMITS)?;
    fs::write(data.join("updates/store-before-update.redb"), "old store")?;
    let refused = go_back_to_copy(&installed.start("v0.1.0"), &set_aside_folder(data)?);
    assert!(refused.is_err_and(|error| error.to_string().contains("gv (")));
    assert!(installed.has(RECORD));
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

fn queued_run(repository_id: String) -> Result<AgentRunRecord> {
    Ok(AgentRunRecord {
        run: AgentRun {
            run_id: AgentRunId::from_bytes([7; 16]),
            run_group_id: RunGroupId::new("update-tests".to_owned())?,
            repository_id,
            display_name: Some("fix-login".to_owned()),
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::LocalTask,
            state: RunState::Queued,
            required_isolation: IsolationClass::MicroVm,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: 0,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        },
        resume_session_id: None,
        source_worktree_path: None,
        task_ref: "update".to_owned(),
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    })
}

#[test]
fn a_run_holds_the_update_only_while_its_worker_lives() -> Outcome {
    let folder = tempfile::tempdir()?;
    let data = folder.path().canonicalize()?;
    fs::create_dir_all(data.join("GitVane.app"))?;
    let staged = stage_update(&GOOD, request(&data, "v0.1.0")?)?;
    let checkout = data.join("checkout");
    git2::Repository::init(&checkout)?;
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(&checkout)?;
    scope.grant_repository_identity(identity, &checkout, GrantSource::UserDialog)?;
    let admission = Arc::new(scope.admit(&checkout)?);
    let common = admission.common().to_path_buf();
    let repository_id = common.to_string_lossy().into_owned();
    let queued = queued_run(repository_id.clone())?;
    let worktree =
        common.join(git_engine::AGENT_WORKTREE_DIRECTORY).join(queued.run.run_id.to_hex());
    let leases = Arc::new(LeaseService::new(1, Arc::new(SystemLeaseClock))?);
    let gate = LeaseMutationAdmission::new(Arc::clone(&scope), leases);
    let worker = gate.acquire_run_lease(Arc::clone(&admission), "worker", "task", &worktree)?;
    let runtime = tokio::runtime::Builder::new_current_thread().build()?;
    let store = open_app_sql_store(&data)?;
    runtime.block_on(store.insert_agent_run(queued.clone()))?;
    let mut preparing = queued.clone();
    preparing.run.state = RunState::Preparing;
    preparing.run.revision = 1;
    preparing.run.attempt = RunAttempt::new(1);
    preparing.lease_id = Some("lease".to_owned());
    preparing.lease_fence = Some(1);
    preparing.owner_instance_id = Some("worker".to_owned());
    let step = AgentRunStep {
        run_id: queued.run.run_id,
        sequence: 2,
        event_sequence: 0,
        attempt: preparing.run.attempt,
        revision: 1,
        run_state: RunState::Preparing,
        kind: RunStepKind::Admission,
        state: RunStepState::Succeeded,
        started_at_ms: 1,
        finished_at_ms: Some(1),
        failure: None,
    };
    runtime.block_on(store.transition_agent_run_admitting(
        queued.run.run_id,
        0,
        preparing,
        step,
        1,
        1,
    ))?;
    drop(store);
    let held = swap_update(&GOOD, &data, staged, std::process::id());
    let named = format!("fix-login in {repository_id}");
    assert!(matches!(held, Err(Error::Validation { reason }) if reason.contains(&named)));
    assert!(!data.join(".GitVane.previous.app").exists());
    drop(worker);
    let staged = stage_update(&GOOD, request(&data, "v0.1.0")?)?;
    swap_update(&GOOD, &data, staged, std::process::id())?;
    Ok(())
}

#[test]
fn a_refused_exchange_leaves_no_staged_app_and_no_store_copy() -> Outcome {
    let folder = tempfile::tempdir()?;
    let data = folder.path().join("data");
    fs::create_dir_all(&data)?;
    drop(open_app_sql_store(&data)?);
    let staged = stage_update(&GOOD, request(&data, "v0.1.0")?)?;
    assert!(swap_update(&GOOD, &data, staged, std::process::id()).is_err());
    assert!(!data.join(".GitVane.update.app").exists());
    assert!(!data.join("updates/store-before-update.redb").exists());
    assert!(!data.join("updates/record.json").exists());
    Ok(())
}

const INFO_PLIST: &str = include_str!("../../../packaging/macos/Info.plist.template");
const RELEASE_WORKFLOW: &str = include_str!("../../../.github/workflows/desktop-bundles.yml");
const IMAGE_TOOL: &str = include_str!("../../../tools/ci/gpui_macos_dmg.py");
const INSTALLED_TAG: &str = "v0.1.0-beta.7";
const NEXT_TAG: &str = "v0.1.0-beta.8";

fn write_bundle(app: &Path, tag: &str) -> std::io::Result<()> {
    let binaries = app.join("Contents/MacOS");
    fs::create_dir_all(&binaries)?;
    let plist = INFO_PLIST.replace("@APP_ID@", APP_IDENTIFIER).replace("@RELEASE_TAG@", tag);
    fs::write(app.join("Contents/Info.plist"), plist)?;
    fs::write(binaries.join("gitvane-gpui"), executable())
}

fn plist_value(plist: &str, key: &str) -> Result<String> {
    plist
        .split_once(&format!("<key>{key}</key>"))
        .and_then(|(_, rest)| rest.split_once("<string>"))
        .and_then(|(_, rest)| rest.split_once("</string>"))
        .map(|(value, _)| value.to_owned())
        .ok_or_else(|| Error::Validation { reason: format!("Info.plist has no {key}") })
}

struct ReleaseTools;

impl BundleTools for ReleaseTools {
    fn attach(&self, _: &Path, mount: &Path) -> Result<()> {
        write_bundle(&mount.join("GitVane.app"), NEXT_TAG).map_err(failed)
    }

    fn detach(&self, mount: &Path) -> Result<()> {
        fs::remove_dir_all(mount).map_err(failed)
    }

    fn info(&self, app: &Path) -> Result<BundleInfo> {
        let plist = fs::read_to_string(app.join("Contents/Info.plist")).map_err(failed)?;
        Ok(BundleInfo {
            identifier: plist_value(&plist, "CFBundleIdentifier")?,
            release_tag: plist_value(&plist, "GitVaneReleaseTag")?,
            executable: plist_value(&plist, "CFBundleExecutable")?,
        })
    }

    fn verify_signature(&self, _: &Path) -> Result<()> {
        Ok(())
    }

    fn copy(&self, from: &Path, to: &Path) -> Result<()> {
        let tag = self.info(from)?.release_tag;
        write_bundle(to, &tag).map_err(failed)
    }

    fn launch(&self, _: &Path) -> Result<()> {
        Ok(())
    }

    fn process_name(&self, _: u32) -> Result<String> {
        Ok("gv".to_owned())
    }
}

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn serve_release(listener: TcpListener) -> std::io::Result<Vec<String>> {
    let sums = format!(
        "{}  gitvane_0.1.0~beta.8_amd64.deb\n{}  GitVane.dmg\n",
        hex(b"package"),
        hex(IMAGE)
    );
    let mut asked = Vec::new();
    for body in [sums.as_bytes(), IMAGE] {
        let (mut stream, _) = listener.accept()?;
        let mut request = Vec::new();
        let mut byte = [0_u8; 1];
        while !request.ends_with(b"\r\n\r\n") {
            stream.read_exact(&mut byte)?;
            request.extend(byte);
        }
        let request = String::from_utf8_lossy(&request);
        asked.extend(request.split_whitespace().nth(1).map(str::to_owned));
        let head = format!(
            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        stream.write_all(head.as_bytes())?;
        stream.write_all(body)?;
    }
    Ok(asked)
}

#[test]
fn the_release_is_made_as_installed_apps_expect_it() {
    let limit = format!("UPDATE_LIMIT = {} * 1024 * 1024", MAX_IMAGE_BYTES / (1024 * 1024));
    assert!(IMAGE_TOOL.contains(&limit));
    assert!(!INFO_PLIST.contains("LSFileQuarantineEnabled"));
    for step in [
        "GITVANE_RELEASE_TAG: ${{ github.ref_type == 'tag' && github.ref_name || '' }}",
        "cp dist/gpui-bundle-linux/*.deb dist/gpui-bundle-linux/*.tar.gz dist/gpui-bundle-macos/*.dmg dist/release/",
        "(cd dist/release && sha256sum -- * > SHA256SUMS)",
    ] {
        assert!(RELEASE_WORKFLOW.contains(step), "{step}");
    }
}

#[tokio::test]
async fn the_next_release_installs_over_this_one_and_starts() -> Outcome {
    let folder = tempfile::tempdir()?;
    let data = folder.path().join("data");
    let applications = folder.path().join("Applications");
    let app = applications.join("GitVane.app");
    write_bundle(&app, INSTALLED_TAG)?;
    fs::create_dir_all(&data)?;
    drop(open_app_sql_store(&data)?);
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let source = ReleaseSource {
        base: format!("http://{}", listener.local_addr()?),
        hosts: vec!["127.0.0.1".to_owned()],
        https_only: false,
    };
    let server = std::thread::spawn(move || serve_release(listener));
    let work = data.join("updates");
    let request = UpdateRequest {
        work: work.clone(),
        app: app.clone(),
        version: "0.1.0-beta.8".to_owned(),
        installed_tag: INSTALLED_TAG.to_owned(),
    };

    download_update(&source, &request, &AtomicBool::new(false)).await?;
    let asked = server.join().map_err(|_| "server thread failed")??;
    let staged = stage_update(&ReleaseTools, request)?;
    swap_update(&ReleaseTools, &data, staged, std::process::id())?;

    assert_eq!(asked, [format!("/{NEXT_TAG}/SHA256SUMS"), format!("/{NEXT_TAG}/GitVane.dmg")]);
    let previous = applications.join(".GitVane.previous.app");
    assert_eq!(ReleaseTools.info(&app)?.release_tag, NEXT_TAG);
    assert_eq!(ReleaseTools.info(&previous)?.release_tag, INSTALLED_TAG);
    assert!(work.join("store-before-update.redb").exists());

    let record = work.join("record.json");
    let left_by_beta_seven = serde_json::json!({
        "app": app, "version": "0.1.0-beta.8", "process": u32::MAX, "starts": 0
    });
    fs::write(&record, left_by_beta_seven.to_string())?;
    let start =
        Starting { tools: &ReleaseTools, data: &data, app: &app, tag: NEXT_TAG, process: 1 };
    assert_eq!(recover_update(&start)?, Startup::Continue);
    drop(open_app_sql_store(&data)?);
    store_opened(&start)?;
    confirm_update(&data, NEXT_TAG)?;

    assert!(!record.exists());
    assert_eq!(take_notice(&data)?, None);
    assert!(!work.join("GitVane.dmg").exists());
    Ok(())
}
