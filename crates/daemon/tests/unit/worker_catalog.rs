use super::*;
use agents::microvm::session::MicroVmWorkerBackend;
use agents::{ContainedWorkerBackend, GuestTask, WorkerProcessLaunch};
use serde_json::{Value, json};
use shared_errors::{MicroVmRefusal, MicroVmStage, WorkerError};
use shared_types::remote_workers::MAX_WORKER_PROFILES;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use workspace_runtime::agent_run_microvm::MicroVmBundle;

const HELPER: &str = "codex";
const HOST_ONLY_HELPER: &str = "/usr/bin/host-only-worker";
const SEARCH_PATH: &str = "/usr/bin:/bin";
struct Home {
    _temporary: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
}
impl Home {
    fn new() -> Self {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        let home = root.join("home");
        fs::create_dir(&home).unwrap();
        fs::set_permissions(&home, fs::Permissions::from_mode(0o755)).unwrap();
        Self { _temporary: temporary, root, home }
    }
    fn config(&self) -> PathBuf {
        self.home.join(CATALOG_DIRECTORY[0])
    }
    fn directory(&self) -> PathBuf {
        catalog_directory(&self.home)
    }
    fn catalog(&self) -> PathBuf {
        self.directory().join(CATALOG_NAME)
    }
    fn provision(&self, body: &[u8]) {
        fs::create_dir(self.config()).unwrap();
        fs::set_permissions(self.config(), fs::Permissions::from_mode(0o755)).unwrap();
        fs::create_dir(self.directory()).unwrap();
        fs::set_permissions(self.directory(), fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(self.catalog(), body).unwrap();
        fs::set_permissions(self.catalog(), fs::Permissions::from_mode(0o600)).unwrap();
    }
    fn load(&self) -> Result<Profiles> {
        load(Some(self.home.clone().into_os_string()))
    }
}

fn entry(id: &str, command: &str) -> Value {
    json!({
        "id": id,
        "label": format!("{id} label"),
        "command": command,
        "arguments": ["--task", id],
        "environment": [
            {"name": "PATH", "value": SEARCH_PATH},
            {"name": "WORKER_MODE", "value": id}
        ]
    })
}
fn catalog(profiles: Vec<Value>) -> Value {
    json!({"version": CATALOG_VERSION, "profiles": profiles})
}
fn bytes(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}
fn valid() -> Value {
    catalog(vec![entry("reviewer", HELPER), entry("summarizer", HELPER)])
}

#[test]
fn nonempty_catalog_loads_public_profiles_and_private_processes() {
    let home = Home::new();
    let expected = valid();
    home.provision(&bytes(&expected));
    let profiles = home.load().unwrap();
    let declared = expected["profiles"].as_array().unwrap();
    assert!(!declared.is_empty());
    assert_eq!(profiles.len(), declared.len());
    for ((profile, process), declared) in profiles.iter().zip(declared) {
        assert_eq!(profile.profile_id.as_str(), declared["id"].as_str().unwrap());
        assert_eq!(profile.label.as_str(), declared["label"].as_str().unwrap());
        let private = format!("{process:?}");
        assert!(private.contains(GUEST_CODEX));
        assert!(private.contains(SEARCH_PATH));
        assert!(private.contains(declared["id"].as_str().unwrap()));
    }
    WorkerHost::new(profiles, LIMITS, LEASE_TTL, HEARTBEAT).unwrap();
}

#[test]
fn unsafe_catalog_layouts_are_refused() {
    let kinds = [
        "catalog-mode",
        "directory-mode",
        "config-group-write",
        "catalog-symlink",
        "directory-symlink",
        "catalog-hardlink",
        "catalog-directory",
    ];
    let mut refused = 0;
    for kind in kinds {
        let home = Home::new();
        let body = bytes(&valid());
        home.provision(&body);
        home.load().unwrap();
        match kind {
            "catalog-mode" => {
                fs::set_permissions(home.catalog(), fs::Permissions::from_mode(0o644)).unwrap()
            }
            "directory-mode" => {
                fs::set_permissions(home.directory(), fs::Permissions::from_mode(0o755)).unwrap()
            }
            "config-group-write" => {
                fs::set_permissions(home.config(), fs::Permissions::from_mode(0o775)).unwrap()
            }
            "catalog-symlink" => {
                let target = home.root.join("retained-catalog");
                fs::rename(home.catalog(), &target).unwrap();
                std::os::unix::fs::symlink(&target, home.catalog()).unwrap();
            }
            "directory-symlink" => {
                let target = home.root.join("retained-directory");
                fs::rename(home.directory(), &target).unwrap();
                std::os::unix::fs::symlink(&target, home.directory()).unwrap();
            }
            "catalog-hardlink" => {
                fs::hard_link(home.catalog(), home.root.join("second-link")).unwrap()
            }
            "catalog-directory" => {
                fs::remove_file(home.catalog()).unwrap();
                fs::create_dir(home.catalog()).unwrap();
                fs::set_permissions(home.catalog(), fs::Permissions::from_mode(0o700)).unwrap();
            }
            _ => unreachable!(),
        }
        if home.load().is_err() {
            refused += 1;
        }
    }
    assert!(refused > 0);
    assert_eq!(refused, kinds.len());
}

#[test]
fn malformed_catalogs_are_refused() {
    let mut unknown_top = valid();
    unknown_top["editor"] = json!(true);
    let mut unknown_profile = valid();
    unknown_profile["profiles"][0]["shell"] = json!("/bin/sh");
    let mut unknown_variable = valid();
    unknown_variable["profiles"][0]["environment"][0]["secret"] = json!(false);
    let mut version = valid();
    version["version"] = json!(CATALOG_VERSION + 1);
    let mut missing_arguments = valid();
    missing_arguments["profiles"][0].as_object_mut().unwrap().remove("arguments");
    let mut duplicate_environment = valid();
    duplicate_environment["profiles"][0]["environment"][1]["name"] = json!("PATH");
    let mut assignment_name = valid();
    assignment_name["profiles"][0]["environment"][0]["name"] = json!("PATH=");
    let mut empty_label = valid();
    empty_label["profiles"][0]["label"] = json!(" ");
    let oversized = (0..=MAX_WORKER_PROFILES)
        .map(|index| entry(&format!("worker-{index}"), HELPER))
        .collect::<Vec<_>>();
    let cases = [
        unknown_top,
        unknown_profile,
        unknown_variable,
        version,
        missing_arguments,
        duplicate_environment,
        assignment_name,
        empty_label,
        catalog(vec![entry("same", HELPER), entry("same", HELPER)]),
        catalog(vec![entry("relative", "bin/codex")]),
        catalog(vec![entry("parent", "/bin/../bin/codex")]),
        catalog(vec![entry("", HELPER)]),
        catalog(oversized),
        json!({"version": 1}),
        json!([]),
    ];
    assert_eq!(parse(&bytes(&valid())).unwrap().len(), 2);
    let refused = cases.iter().filter(|case| parse(&bytes(case)).is_err()).count();
    assert!(refused > 0);
    assert_eq!(refused, cases.len());
    let home = Home::new();
    home.provision(&bytes(&cases[0]));
    assert!(home.load().is_err());
}

#[test]
fn unsupported_host_executable_not_admitted() {
    let legacy = json!({"id":"host","label":"Host","executable":"/bin/codex","arguments":[],"environment":[]});
    assert!(parse(&bytes(&catalog(vec![legacy]))).is_err());
    let commands = ["/bin/codex", HOST_ONLY_HELPER, "host-tool"];
    assert!(!commands.is_empty());
    for command in commands {
        let error = parse(&bytes(&catalog(vec![entry(command, command)]))).err().unwrap();
        match error {
            Error::Io { source, .. } => assert!(matches!(
                source.get_ref().and_then(|error| error.downcast_ref::<shared_errors::Error>()),
                Some(shared_errors::Error::MicroVmRefused {
                    stage: MicroVmStage::Preflight,
                    reason: MicroVmRefusal::InvalidGuestProtocol,
                })
            )),
            other => panic!("unexpected error: {other:?}"),
        }
    }
    let home = Home::new();
    home.provision(&bytes(&catalog(vec![entry("host-only", HOST_ONLY_HELPER)])));
    assert!(home.load().is_err());
}

#[test]
fn missing_vm_bundle_refuses_launch() {
    let home = Home::new();
    assert!(!include_str!("../../../workspace-runtime/src/guest_image_pins.txt").is_empty());
    assert!(matches!(
        MicroVmBundle::locate(&home.root, &home.home),
        Err(shared_errors::Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::GuestLayerUnavailable,
        })
    ));
    let profiles = parse(&bytes(&catalog(vec![entry("codex", HELPER)]))).unwrap();
    assert_eq!(profiles.len(), 1);
    let (_, process) = profiles.into_iter().next().unwrap();
    let task = GuestTask::new(WorkerProcessLaunch {
        profile: Arc::new(process),
        input: None,
        limits: LIMITS,
    })
    .unwrap();
    assert!(matches!(
        MicroVmWorkerBackend::unavailable(shared_errors::Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::InvalidGuestDigest,
        })
        .preflight(&task),
        Err(WorkerError::Operation(shared_errors::Error::MicroVmRefused {
            stage: MicroVmStage::Artifact,
            reason: MicroVmRefusal::InvalidGuestDigest,
        }))
    ));
}

#[test]
fn supported_profile_resolves_to_guest_command() {
    let commands = [("codex", GUEST_CODEX), ("claude", GUEST_CLAUDE), ("git", GUEST_GIT)];
    assert!(!commands.is_empty());
    for (command, guest_path) in commands {
        let profiles = parse(&bytes(&catalog(vec![entry(command, command)]))).unwrap();
        assert_eq!(profiles.len(), 1);
        let (listed, process) = &profiles[0];
        assert_eq!(listed.profile_id.as_str(), command);
        assert_eq!(process.executable(), Path::new(guest_path));
    }
}
