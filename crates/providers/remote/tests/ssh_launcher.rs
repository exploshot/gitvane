#![cfg(unix)]

use providers_remote::{
    DAEMON_READY_NONCE_ENV, DAEMON_READY_NONCE_HEX_BYTES, OWNED_DATA_BUSY_EXIT,
    OWNED_DATA_BUSY_MARKER, SshDaemonLauncher, SshLauncherConfig, runs_under_required_profile,
};
use shared_errors::{AppArmorCause, RemoteConnectError as Error, RemoteConnectPhase as Phase};
use shared_types::daemon_bootstrap::{
    BootstrapInstallDisposition, DaemonBootstrapReceipt, decode_bootstrap_request,
};
use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

const DEADLINE: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(10);
const ROOT: &str = "GITVANE_FIXTURE_ROOT";
const MODE: &str = "GITVANE_FIXTURE_MODE";
const HELPER: &str = "ssh_launcher_process_helper";
const SSH_SHIM: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/ssh-shim.sh");
const DAEMON_FAILURE_EXIT: i32 = 17;
const PACKAGED_RESOURCES: &str = "/usr/lib/GitVane";
const RESOURCE_REFUSAL_EXIT: i32 = 94;
const RESOURCE_REFUSAL_MARKER: &str = "GITVANE_RESOURCE_DIRECTORY_UNAVAILABLE";
const FIXTURE_EXECUTABLE_MODE: u32 = 0o755;

struct Fixture {
    root: tempfile::TempDir,
    executable: PathBuf,
    known_hosts: PathBuf,
}

impl Fixture {
    fn new(mode: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let executable = root.path().join("ssh-shim.sh");
        std::os::unix::fs::symlink(SSH_SHIM, &executable).unwrap();
        let known_hosts = root.path().join("known_hosts");
        fs::write(&known_hosts, b"fixture host-key population\n").unwrap();
        fs::write(
            root.path().join("shim-executable"),
            std::env::current_exe().unwrap().to_str().unwrap(),
        )
        .unwrap();
        fs::write(root.path().join("shim-helper"), test_support::sibling_test(HELPER)).unwrap();
        fs::write(root.path().join("shim-mode"), mode).unwrap();
        Self { root, executable, known_hosts }
    }
    fn shell(mode: &str) -> Self {
        let fixture = Self::new(mode);
        fs::remove_file(fixture.root.path().join("shim-helper")).unwrap();
        fs::write(fixture.root.path().join("shim-apparmor-fixture"), b"").unwrap();
        fs::write(fixture.root.path().join("remote-platform"), b"Linux\n").unwrap();
        fs::write(fixture.root.path().join("resource-owner"), b"0\n").unwrap();
        let directory = fixture.root.path().join("bin");
        fs::create_dir(&directory).unwrap();
        for (name, script) in [
            ("uname", "#!/bin/sh\ncat \"$GITVANE_FIXTURE_ROOT/remote-platform\"\n"),
            (
                "stat",
                "#!/bin/sh\ncase \"$2\" in\n%u) cat \"$GITVANE_FIXTURE_ROOT/resource-owner\" ;;\n%a|%h) case \"$(/usr/bin/uname -s)\" in\nDarwin) case \"$2\" in\n%a) /usr/bin/stat -f '%OLp' \"$4\" ;;\n%h) /usr/bin/stat -f '%l' \"$4\" ;;\nesac ;;\nLinux) /usr/bin/stat \"$@\" ;;\n*) exit 1 ;;\nesac ;;\n*) exit 1 ;;\nesac\n",
            ),
        ] {
            let executable = directory.join(name);
            fs::write(&executable, script).unwrap();
            fs::set_permissions(executable, fs::Permissions::from_mode(FIXTURE_EXECUTABLE_MODE))
                .unwrap();
        }
        if mode != "apparmor-absent" {
            fs::write(fixture.root.path().join("apparmor-enabled"), b"Y\n").unwrap();
            let profiles: &[u8] = if matches!(mode, "apparmor-loaded" | "apparmor-bypass") {
                b"gitvane (enforce)\n"
            } else {
                b""
            };
            fs::write(fixture.root.path().join("apparmor-profiles"), profiles).unwrap();
        }
        if matches!(mode, "apparmor-loaded" | "apparmor-bypass") {
            let directory = fixture.root.path().join("bin");
            let executable = directory.join("aa-exec");
            let script: &[u8] = match mode {
                "apparmor-loaded" => b"#!/bin/sh\nprintf '%s\\n' \"$@\" >\"$GITVANE_RESOURCE_DIR/apparmor-argv\"\nprintf 'gitvane (enforce)\\n' >\"$GITVANE_RESOURCE_DIR/apparmor-label\"\nshift 3\nexec \"$@\"\n",
                "apparmor-bypass" => b"#!/bin/sh\nprintf '%s\\n' \"$@\" >\"$GITVANE_RESOURCE_DIR/apparmor-argv\"\nshift 3\nexec \"$@\"\n",
                _ => panic!("invalid AppArmor fixture mode"),
            };
            fs::write(&executable, script).unwrap();
            fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
        }
        fs::create_dir_all(fixture.trusted_resources().join("sidecars")).unwrap();
        for name in ["cloud-hypervisor", "virtiofsd", "manifest.json"] {
            let path = fixture.trusted_resources().join("sidecars").join(name);
            fs::write(&path, b"packaged sidecar fixture").unwrap();
            fs::set_permissions(path, fs::Permissions::from_mode(FIXTURE_EXECUTABLE_MODE)).unwrap();
        }
        fixture
    }
    fn trusted_resources(&self) -> PathBuf {
        self.root.path().join("trusted-resources")
    }
    fn shell_receipt(&self) -> DaemonBootstrapReceipt {
        let managed_home = self.root.path().join("managed-home");
        let runtime_base = self.root.path().join("runtime");
        let prepared =
            receipt_with_paths(managed_home.to_str().unwrap(), runtime_base.to_str().unwrap());
        let executable = Path::new(prepared.executable_path());
        fs::create_dir_all(executable.parent().unwrap()).unwrap();
        fs::write(
            executable,
            b"#!/bin/sh\nif [ -n \"${GITVANE_REQUIRED_APPARMOR_PROFILE-}\" ]; then\n  [ \"$(cat \"$GITVANE_RESOURCE_DIR/apparmor-label\" 2>/dev/null)\" = \"$GITVANE_REQUIRED_APPARMOR_PROFILE\" ] || { printf 'GITVANE_APPARMOR_PROFILE_UNAVAILABLE %s\\n' \"$GITVANE_READY_NONCE\" >&2; exit 93; }\nfi\nprintf '%s\\n' \"$1\" \"$2\" >\"$GITVANE_RESOURCE_DIR/daemon-started.tmp\"\nmv \"$GITVANE_RESOURCE_DIR/daemon-started.tmp\" \"$GITVANE_RESOURCE_DIR/daemon-started\"\nif [ -f \"$GITVANE_RESOURCE_DIR/daemon-failure-exit\" ]; then exit \"$(cat \"$GITVANE_RESOURCE_DIR/daemon-failure-exit\")\"; fi\nprintf 'GitVane daemon ready %s\\n' \"$GITVANE_READY_NONCE\"\ncat >/dev/null\n",
        )
        .unwrap();
        fs::set_permissions(executable, fs::Permissions::from_mode(0o755)).unwrap();
        prepared
    }
    fn config(&self) -> SshLauncherConfig {
        SshLauncherConfig {
            ssh_binary: self.executable.clone(),
            known_hosts: self.known_hosts.clone(),
            host: "fixture.example.test".to_owned(),
            user: Some("fixture-user".to_owned()),
            port: 2222,
            pinned_host: None,
            pinned_proxy_command: None,
            pinned_proxy_jump: None,
            graceful_timeout: Duration::from_millis(200),
        }
    }
    async fn ready(&self) -> rustix::process::Pid {
        wait_file(&self.root.path().join("ready")).await;
        rustix::process::Pid::from_raw(
            fs::read_to_string(self.root.path().join("pid")).unwrap().parse().unwrap(),
        )
        .unwrap()
    }
    fn arguments(&self) -> Vec<String> {
        let bytes = fs::read(self.root.path().join("argv")).unwrap();
        let args: Vec<_> = bytes
            .split(|byte| *byte == 0)
            .filter(|arg| !arg.is_empty())
            .map(|arg| String::from_utf8(arg.to_vec()).unwrap())
            .collect();
        assert!(args.len() > 25);
        args
    }
}

async fn wait_file(path: &Path) {
    tokio::time::timeout(DEADLINE, async {
        while !path.exists() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap();
}

async fn reaped(pid: rustix::process::Pid) {
    tokio::time::timeout(DEADLINE, async {
        loop {
            match rustix::process::test_kill_process(pid) {
                Err(error) if error == rustix::io::Errno::SRCH => break,
                Ok(()) => tokio::time::sleep(POLL).await,
                Err(error) => panic!("could not inspect fixture child: {error}"),
            }
        }
    })
    .await
    .unwrap();
}

fn receipt() -> DaemonBootstrapReceipt {
    receipt_with_paths("/home/fixture", "/run/user/1000")
}

fn receipt_with_paths(managed_home: &str, runtime_base: &str) -> DaemonBootstrapReceipt {
    let manifest = serde_json::json!({"schemaVersion":1,"product":"gitvane-daemon","binaryVersion":env!("CARGO_PKG_VERSION"),"protocolVersion":shared_types::remote_protocol::REMOTE_PROTOCOL_VERSION,"target":"x86_64-unknown-linux-musl","byteLength":1,"sha256":"a".repeat(64)});
    let wire = serde_json::json!({"schemaVersion":1,"managedHome":managed_home,"runtimeBase":runtime_base,"sessionId":"1".repeat(32),"artifactManifestJson":manifest.to_string(),"repositories":[{"label":"Fixture repository","path":"/srv/fixture-repo"}]});
    let request =
        decode_bootstrap_request(&serde_json::to_vec(&wire).unwrap(), env!("CARGO_PKG_VERSION"))
            .unwrap();
    assert_eq!(request.repositories().len(), 1);
    DaemonBootstrapReceipt::prepared(&request, BootstrapInstallDisposition::Installed)
}

#[tokio::test]
async fn retained_launcher_uses_fixed_trust_arguments_and_owner_eof_reaps_child() {
    let fixture = Fixture::new("graceful");
    let prepared = receipt();
    let mut launcher = SshDaemonLauncher::start(fixture.config(), &prepared).unwrap();
    let pid = fixture.ready().await;
    assert!(launcher.is_running());
    assert!(
        tokio::time::timeout(Duration::from_millis(400), launcher.wait_for_exit()).await.is_err()
    );
    assert!(launcher.is_running());
    let args = fixture.arguments();
    let expected = [
        "StrictHostKeyChecking=yes",
        "BatchMode=yes",
        "UpdateHostKeys=no",
        "ForwardAgent=no",
        "ForwardX11=no",
        "ControlMaster=no",
        "ControlPath=none",
        "PermitLocalCommand=no",
        "RemoteCommand=none",
        "ForkAfterAuthentication=no",
        "ConnectTimeout=10",
        "ServerAliveInterval=5",
        "ServerAliveCountMax=3",
    ];
    let matched: Vec<_> = expected
        .iter()
        .map(|option| args.iter().filter(|argument| argument.as_str() == *option).count())
        .collect();
    assert_eq!(matched.len(), 13);
    for count in matched {
        assert_eq!(count, 1);
    }
    assert!(!args.iter().any(|argument| argument == "-F"));
    assert!(args.windows(2).any(|pair| pair == ["-p", "2222"]));
    assert!(args.windows(2).any(|pair| pair == ["-l", "fixture-user"]));
    let remote = match args.last() {
        Some(remote) => remote,
        None => panic!("missing remote command"),
    };
    let (assignment, command) = match remote.split_once(' ') {
        Some(parts) => parts,
        None => panic!("missing readiness assignment"),
    };
    let nonce = match assignment
        .strip_suffix(';')
        .and_then(|value| value.strip_prefix(&format!("{DAEMON_READY_NONCE_ENV}='")))
        .and_then(|value| value.strip_suffix('\''))
    {
        Some(nonce) => nonce,
        None => panic!("invalid readiness assignment"),
    };
    assert_eq!(nonce.len(), DAEMON_READY_NONCE_HEX_BYTES);
    assert!(nonce.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte)));
    let mut resources = PathBuf::from(prepared.executable_path());
    assert!(resources.pop());
    let executable = prepared.executable_path();
    let runtime = prepared.runtime_directory();
    let expected_command = format!(
        "GITVANE_RESOURCE_DIR='{}'; \
         PATH='/run/current-system/sw/bin:/usr/bin:/bin'; export PATH; \
         export {DAEMON_READY_NONCE_ENV} GITVANE_RESOURCE_DIR; unset GITVANE_REQUIRED_APPARMOR_PROFILE; \
         resource_name=.; gitvane_resource_refusal() {{ printf '%s %s\\n' '{RESOURCE_REFUSAL_MARKER} {nonce}' \"$resource_name\" >&2; exit {RESOURCE_REFUSAL_EXIT}; }}; \
         platform=$(uname -s) || gitvane_resource_refusal; \
         case \"$platform\" in \
           Linux) if [ ! -e '{PACKAGED_RESOURCES}' ] && [ ! -L '{PACKAGED_RESOURCES}' ]; then \
               exec '{executable}' --serve-owned '{runtime}'; \
             fi; \
             GITVANE_RESOURCE_DIR='{PACKAGED_RESOURCES}'; \
             root_uid=0; non_root_write_mode=18; single_link=1; \
             for resource_name in . sidecars sidecars/cloud-hypervisor sidecars/virtiofsd sidecars/manifest.json; do \
               resource_path=\"$GITVANE_RESOURCE_DIR\"; \
               if [ \"$resource_name\" != . ]; then resource_path=\"$resource_path/$resource_name\"; fi; \
               [ ! -L \"$resource_path\" ] || gitvane_resource_refusal; \
               case \"$resource_name\" in \
                 .|sidecars) [ -d \"$resource_path\" ] || gitvane_resource_refusal ;; \
                 *) [ -f \"$resource_path\" ] && [ -r \"$resource_path\" ] || gitvane_resource_refusal; \
                    links=$(stat -c '%h' -- \"$resource_path\" 2>/dev/null) || gitvane_resource_refusal; \
                    [ \"$links\" = \"$single_link\" ] || gitvane_resource_refusal ;; \
               esac; \
               owner=$(stat -c '%u' -- \"$resource_path\" 2>/dev/null) || gitvane_resource_refusal; \
               mode=$(stat -c '%a' -- \"$resource_path\" 2>/dev/null) || gitvane_resource_refusal; \
               case \"$mode\" in ''|*[!0-7]*|?????*) gitvane_resource_refusal ;; esac; \
               [ \"$owner\" = \"$root_uid\" ] && [ \"$((0$mode & non_root_write_mode))\" -eq 0 ] || gitvane_resource_refusal; \
               case \"$resource_name\" in sidecars/cloud-hypervisor|sidecars/virtiofsd) [ -x \"$resource_path\" ] || gitvane_resource_refusal ;; esac; \
             done ;; \
           Darwin) ;; \
           *) gitvane_resource_refusal ;; \
         esac; \
         gitvane_profile_refusal() {{ printf '%s\\n' 'GITVANE_APPARMOR_PROFILE_UNAVAILABLE {nonce}' >&2; exit 93; }}; \
         gitvane_exec_refusal() {{ printf '%s\\n' 'GITVANE_APPARMOR_EXEC_MISSING {nonce}' >&2; exit 96; }}; \
         if [ -e /sys/module/apparmor/parameters/enabled ]; then \
           case \"$(cat /sys/module/apparmor/parameters/enabled)\" in \
             Y) [ -r /sys/kernel/security/apparmor/profiles ] && grep -Fxq 'gitvane (enforce)' /sys/kernel/security/apparmor/profiles || gitvane_profile_refusal; \
                [ -x /usr/bin/aa-exec ] || gitvane_exec_refusal; \
                GITVANE_REQUIRED_APPARMOR_PROFILE='gitvane (enforce)'; export GITVANE_REQUIRED_APPARMOR_PROFILE; \
                /usr/bin/aa-exec -p gitvane -- '{executable}' --serve-owned '{runtime}'; status=$?; \
                if [ \"$status\" -eq 0 ]; then exit 0; fi; \
                if [ -r /sys/kernel/security/apparmor/profiles ] && grep -Fxq 'gitvane (enforce)' /sys/kernel/security/apparmor/profiles; then exit \"$status\"; fi; \
                gitvane_profile_refusal ;; \
             N) ;; \
             *) gitvane_profile_refusal ;; \
           esac; \
         fi; \
         exec '{executable}' --serve-owned '{runtime}'",
        resources.display()
    );
    assert_eq!(command, expected_command);
    assert!(!args.iter().any(|argument| argument.contains("token")));
    let result = tokio::time::timeout(DEADLINE, launcher.shutdown()).await.unwrap().unwrap();
    assert_eq!(result.code, Some(0));
    assert!(!result.stdout.bytes.is_empty());
    assert_eq!(fs::read(fixture.root.path().join("eof")).unwrap(), b"owner eof");
    reaped(pid).await;
}

#[tokio::test]
async fn loaded_apparmor_profile_transitions_daemon_launch() {
    let fixture = Fixture::shell("apparmor-loaded");
    let prepared = fixture.shell_receipt();
    let launcher = SshDaemonLauncher::start(fixture.config(), &prepared).unwrap();
    let resources = fixture.trusted_resources();
    wait_file(&resources.join("daemon-started")).await;
    assert_eq!(
        fs::read_to_string(resources.join("daemon-started")).unwrap(),
        format!("--serve-owned\n{}\n", prepared.runtime_directory())
    );
    let argv = fs::read_to_string(resources.join("apparmor-argv")).unwrap();
    let argv: Vec<_> = argv.lines().collect();
    assert!(!argv.is_empty());
    assert_eq!(
        argv,
        [
            "-p",
            "gitvane",
            "--",
            prepared.executable_path(),
            "--serve-owned",
            prepared.runtime_directory()
        ]
    );
    assert_eq!(
        tokio::time::timeout(DEADLINE, launcher.shutdown()).await.unwrap().unwrap().code,
        Some(0)
    );
}

#[tokio::test]
async fn substituted_aa_exec_cannot_launch_unconfined_daemon() {
    let fixture = Fixture::shell("apparmor-bypass");
    let prepared = fixture.shell_receipt();
    let mut launcher = SshDaemonLauncher::start(fixture.config(), &prepared).unwrap();
    let error =
        tokio::time::timeout(DEADLINE, launcher.wait_for_exit()).await.unwrap().unwrap_err();
    assert!(matches!(
        &error,
        Error::AppArmorProfileUnavailable {
            profile: "gitvane",
            cause: AppArmorCause::ProfileNotLoaded
        }
    ));
    let resources = fixture.trusted_resources();
    assert!(resources.join("apparmor-argv").exists());
    assert!(!resources.join("daemon-started").exists());
    assert!(matches!(
        launcher.shutdown().await,
        Err(Error::AppArmorProfileUnavailable {
            profile: "gitvane",
            cause: AppArmorCause::ProfileNotLoaded
        })
    ));
}

#[test]
fn only_the_enforced_profile_alone_or_stacked_with_unconfined_counts_as_confined() {
    for label in ["gitvane (enforce)\n", "gitvane//&unconfined (enforce)\n"] {
        assert!(runs_under_required_profile(label), "{label}");
    }
    for label in [
        "gitvane//&unconfined (complain)\n",
        "gitvane//&unconfined (mixed)\n",
        "gitvane//&unconfined\n",
        "gitvane//tools//&unconfined (enforce)\n",
        "gitvane-virtiofsd//&unconfined (enforce)\n",
        "chrome//&gitvane (enforce)\n",
        "gitvane//&unconfined//&unprivileged_userns (enforce)\n",
        "gitvane (complain)\n",
        "gitvane//tools (enforce)\n",
        "unconfined\n",
        "",
    ] {
        assert!(!runs_under_required_profile(label), "{label}");
    }
}

#[tokio::test]
async fn missing_apparmor_profile_refuses_daemon_launch_with_typed_failure() {
    let fixture = Fixture::shell("apparmor-unloaded");
    let prepared = fixture.shell_receipt();
    let mut launcher = SshDaemonLauncher::start(fixture.config(), &prepared).unwrap();
    let error =
        tokio::time::timeout(DEADLINE, launcher.wait_for_exit()).await.unwrap().unwrap_err();
    assert!(matches!(
        &error,
        Error::AppArmorProfileUnavailable {
            profile: "gitvane",
            cause: AppArmorCause::ProfileNotLoaded
        }
    ));
    assert!(!fixture.arguments().is_empty());
    assert!(matches!(
        launcher.shutdown().await,
        Err(Error::AppArmorProfileUnavailable {
            profile: "gitvane",
            cause: AppArmorCause::ProfileNotLoaded
        })
    ));
    let resources = Path::new(prepared.executable_path()).parent().unwrap();
    assert!(!resources.join("daemon-started").exists());
    assert!(!resources.join("apparmor-argv").exists());
}

async fn assert_resource_refusal(fixture: &Fixture, expected_path: &str) {
    let prepared = fixture.shell_receipt();
    let mut launcher = SshDaemonLauncher::start(fixture.config(), &prepared).unwrap();
    let error =
        tokio::time::timeout(DEADLINE, launcher.wait_for_exit()).await.unwrap().unwrap_err();
    assert!(
        matches!(&error, Error::ResourceDirectoryUnavailable { path } if *path == expected_path)
    );
    assert!(error.to_string().contains(expected_path));
    assert_eq!(
        error.typed_code_class(),
        ("remote_connect_resource_directory_unavailable", shared_errors::ErrorClass::Refused)
    );
    assert!(!fixture.arguments().is_empty());
    assert!(!fixture.trusted_resources().join("daemon-started").exists());
    assert!(!fixture.trusted_resources().join("apparmor-argv").exists());
    assert!(
        !Path::new(prepared.executable_path()).parent().unwrap().join("daemon-started").exists()
    );
    assert!(
        matches!(launcher.shutdown().await, Err(Error::ResourceDirectoryUnavailable { path }) if path == expected_path)
    );
}

#[tokio::test]
async fn absent_package_launches_with_the_per_user_resource_directory_and_without_apparmor() {
    let mut checked = 0;
    for mode in ["apparmor-absent", "apparmor-unloaded"] {
        let fixture = Fixture::shell(mode);
        fs::remove_dir_all(fixture.trusted_resources()).unwrap();
        let prepared = fixture.shell_receipt();
        let directory = Path::new(prepared.executable_path()).parent().unwrap().to_path_buf();
        let record = directory.join("package-absent-launch");
        fs::write(
            prepared.executable_path(),
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"${{GITVANE_RESOURCE_DIR-unset}}\" \"${{GITVANE_REQUIRED_APPARMOR_PROFILE-unset}}\" \"$1\" >'{}.tmp'\nmv '{}.tmp' '{}'\nprintf 'GitVane daemon ready %s\\n' \"$GITVANE_READY_NONCE\"\ncat >/dev/null\n",
                record.display(),
                record.display(),
                record.display()
            ),
        )
        .unwrap();
        let launcher = SshDaemonLauncher::start(fixture.config(), &prepared).unwrap();
        wait_file(&record).await;
        let lines: Vec<_> =
            fs::read_to_string(&record).unwrap().lines().map(str::to_owned).collect();
        assert_eq!(
            lines,
            [directory.display().to_string(), "unset".to_owned(), "--serve-owned".to_owned()]
        );
        assert!(!fixture.trusted_resources().exists());
        assert_eq!(launcher.shutdown().await.unwrap().code, Some(0));
        checked += 1;
    }
    assert_eq!(checked, 2);
}

#[tokio::test]
async fn writable_packaged_directories_return_typed_refusal() {
    const UNSAFE_MODES: [u32; 2] = [0o775, 0o757];
    let mut checked = 0;
    for directory in ["", "sidecars"] {
        for mode in UNSAFE_MODES {
            let fixture = Fixture::shell("apparmor-loaded");
            fs::set_permissions(
                fixture.trusted_resources().join(directory),
                fs::Permissions::from_mode(mode),
            )
            .unwrap();
            assert_resource_refusal(
                &fixture,
                format!("{PACKAGED_RESOURCES}/{directory}").trim_end_matches('/'),
            )
            .await;
            checked += 1;
        }
    }
    assert_eq!(checked, 4);
}

#[tokio::test]
async fn symlinked_packaged_directories_return_typed_refusal() {
    let mut checked = 0;
    for directory in ["", "sidecars"] {
        let fixture = Fixture::shell("apparmor-loaded");
        let path: PathBuf = fixture.trusted_resources().join(directory).components().collect();
        let moved = fixture.root.path().join("moved-resources");
        fs::rename(&path, &moved).unwrap();
        std::os::unix::fs::symlink(moved, path).unwrap();
        assert_resource_refusal(
            &fixture,
            format!("{PACKAGED_RESOURCES}/{directory}").trim_end_matches('/'),
        )
        .await;
        checked += 1;
    }
    assert_eq!(checked, 2);
}

fn owned_data_busy_launcher(fixture: &Fixture, marker: &str, code: i32) -> SshDaemonLauncher {
    let prepared = fixture.shell_receipt();
    fs::write(
        prepared.executable_path(),
        format!("#!/bin/sh\nprintf '%s\\n' \"{marker}\" >&2\nexit {code}\n"),
    )
    .unwrap();
    SshDaemonLauncher::start(fixture.config(), &prepared).unwrap()
}

#[tokio::test]
async fn owned_data_busy_marker_returns_typed_busy_refusal() {
    let fixture = Fixture::shell("apparmor-absent");
    let marker = format!("{OWNED_DATA_BUSY_MARKER} ${DAEMON_READY_NONCE_ENV}");
    let mut launcher = owned_data_busy_launcher(&fixture, &marker, OWNED_DATA_BUSY_EXIT);
    let error =
        tokio::time::timeout(DEADLINE, launcher.wait_for_exit()).await.unwrap().unwrap_err();
    let Error::Protocol(refusal) = error else { panic!("unexpected launch error: {error}") };
    assert!(matches!(refusal, shared_errors::Error::OwnedRemoteDataBusy));
    assert_eq!(refusal.code(), "owned_remote_data_busy");
    assert!(matches!(
        launcher.shutdown().await,
        Err(Error::Protocol(shared_errors::Error::OwnedRemoteDataBusy))
    ));
}

#[tokio::test]
async fn resource_refusal_requires_matching_nonce_line_and_exit() {
    let mut checked = 0;
    for (marker, code) in [
        ("", RESOURCE_REFUSAL_EXIT),
        ("GITVANE_RESOURCE_DIRECTORY_UNAVAILABLE $GITVANE_READY_NONCE", RESOURCE_REFUSAL_EXIT),
        (
            "GITVANE_RESOURCE_DIRECTORY_UNAVAILABLE $GITVANE_READY_NONCE ../unknown",
            RESOURCE_REFUSAL_EXIT,
        ),
        (
            "GITVANE_RESOURCE_DIRECTORY_UNAVAILABLE wrong-nonce sidecars/virtiofsd",
            RESOURCE_REFUSAL_EXIT,
        ),
        (
            "prefix GITVANE_RESOURCE_DIRECTORY_UNAVAILABLE $GITVANE_READY_NONCE sidecars/virtiofsd",
            RESOURCE_REFUSAL_EXIT,
        ),
        (
            "GITVANE_RESOURCE_DIRECTORY_UNAVAILABLE $GITVANE_READY_NONCE sidecars/virtiofsd suffix",
            RESOURCE_REFUSAL_EXIT,
        ),
        (
            "GITVANE_RESOURCE_DIRECTORY_UNAVAILABLE $GITVANE_READY_NONCE sidecars/virtiofsd",
            DAEMON_FAILURE_EXIT,
        ),
    ] {
        let fixture = Fixture::shell("apparmor-absent");
        let prepared = fixture.shell_receipt();
        fs::write(
            prepared.executable_path(),
            format!("#!/bin/sh\nprintf '%s\\n' \"{marker}\" >&2\nexit {code}\n"),
        )
        .unwrap();
        let mut launcher = SshDaemonLauncher::start(fixture.config(), &prepared).unwrap();
        assert_eq!(
            tokio::time::timeout(DEADLINE, launcher.wait_for_exit()).await.unwrap().unwrap(),
            Some(code)
        );
        assert!(
            matches!(launcher.shutdown().await, Err(Error::Exited { phase: Phase::Launch, code: Some(actual) }) if actual == code)
        );
        checked += 1;
    }
    assert_eq!(checked, 7);
}

#[test]
#[ignore]
fn ssh_launcher_process_helper() {
    let root = PathBuf::from(std::env::var(ROOT).unwrap());
    let mode = std::env::var(MODE).unwrap();
    fs::write(root.join("pid"), std::process::id().to_string()).unwrap();
    fs::write(root.join("ready"), b"ready").unwrap();
    let mut input = Vec::new();
    std::io::stdin().read_to_end(&mut input).unwrap();
    assert!(input.is_empty());
    fs::write(root.join("eof"), b"owner eof").unwrap();
    assert_eq!(mode, "graceful");
}
