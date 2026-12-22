#![cfg(unix)]

use agents::{LeaseService, SystemLeaseClock};
use shared_errors::{AgentRunError, Error, InvalidRequestSite, MicroVmRefusal};
use shared_types::AgentCli;
use shared_types::agent_runtime::{
    AgentRunId, AgentRunInput, AgentRunRequest, BoundedText, IsolationClass, RunKind,
};
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Arc;
use store::open_app_sql_store;
use workspace_runtime::agent_run_launch::{LOCAL_TASK_PROFILE, RunLaunchConfig};
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const HOST_PROGRAM: &str = "/bin/sh";
const HOST_SECRET: &str = "fixture-host-secret";
const HOST_ENVIRONMENT: &str = "GITVANE_TEST_SECRET";
const GUEST_ARGUMENT: &str = "--review";
const GUEST_PROGRAM: &str = "codex";
const GUEST_ENVIRONMENT: &str = "GITVANE_GUEST_MODE";
const UNKNOWN_PROFILE: &str = "unknown";
const WORKERS: usize = 1;
const TASK_REF: &str = "fixture-task";

fn trusted_profile() -> RunLaunchConfig {
    let mut config = RunLaunchConfig::default();
    config
        .insert(
            LOCAL_TASK_PROFILE.to_owned(),
            PathBuf::from(HOST_PROGRAM),
            vec![OsString::from(HOST_SECRET)],
            vec![(OsString::from(HOST_ENVIRONMENT), OsString::from(HOST_SECRET))],
        )
        .expect("trusted profile");
    config
}

#[test]
fn guest_launch_uses_typed_cli_without_host_profile() {
    let cases = [(AgentCli::Codex, "codex"), (AgentCli::ClaudeCode, "claude")];
    let population = cases.len();
    assert!(population > 0);
    for (cli, expected_guest) in cases {
        let config = RunLaunchConfig::default().with_installed_guest_image();
        assert_eq!(
            config.resolve_guest_run(cli).expect("guest launch").profile.program,
            expected_guest
        );
        assert!(matches!(
            config.resolve_configured_local_task(),
            Err(Error::MicroVmRefused { reason: MicroVmRefusal::MissingLaunchProfile, .. })
        ));
    }
    let mut overridden = trusted_profile();
    overridden
        .insert_guest(LOCAL_TASK_PROFILE.to_owned(), "claude".to_owned(), vec![], vec![])
        .expect("developer guest override");
    assert_eq!(
        overridden.resolve_guest(LOCAL_TASK_PROFILE).expect("guest override").program,
        "claude"
    );
    assert!(matches!(
        overridden.resolve_guest_run(AgentCli::Codex),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::InvalidGuestProtocol, .. })
    ));
    assert_eq!(
        overridden.resolve_guest_run(AgentCli::ClaudeCode).expect("selected guest").profile.program,
        "claude"
    );
}

#[test]
fn guest_profile_has_identifiers_without_host_path_or_secret() {
    let mut config = trusted_profile();
    config
        .insert_guest(
            LOCAL_TASK_PROFILE.to_owned(),
            GUEST_PROGRAM.to_owned(),
            vec![GUEST_ARGUMENT.to_owned()],
            vec![GUEST_ENVIRONMENT.to_owned()],
        )
        .expect("guest identifiers");
    let profile = config.resolve_guest(LOCAL_TASK_PROFILE).expect("guest profile");
    assert_eq!(profile.program, GUEST_PROGRAM);
    assert_eq!(profile.arguments, [GUEST_ARGUMENT]);
    assert_eq!(profile.environment_names, [GUEST_ENVIRONMENT]);
    let printed = format!("{profile:?}");
    assert!(!printed.contains(HOST_PROGRAM));
    assert!(!printed.contains(HOST_SECRET));
    assert!(!printed.contains(HOST_ENVIRONMENT));
}

#[test]
fn unknown_and_malformed_guest_profiles_refuse() {
    let mut config = trusted_profile();
    let cases = [
        (UNKNOWN_PROFILE, vec![GUEST_ARGUMENT.to_owned()]),
        (LOCAL_TASK_PROFILE, vec![HOST_PROGRAM.to_owned()]),
        (LOCAL_TASK_PROFILE, vec![format!("--token={HOST_SECRET}")]),
    ];
    let population = cases.len();
    assert!(population > 0);
    assert!(matches!(
        config.insert_guest(
            LOCAL_TASK_PROFILE.to_owned(),
            "unknown-cli".to_owned(),
            vec![],
            vec![]
        ),
        Err(Error::AgentRun {
            reason: AgentRunError::InvalidRequest { site: InvalidRequestSite::CliProfileInvalid }
        })
    ));
    let mut refused = 0;
    for (name, arguments) in cases {
        if name == UNKNOWN_PROFILE {
            assert!(matches!(
                config.resolve_guest(name),
                Err(Error::AgentRun {
                    reason: AgentRunError::InvalidRequest {
                        site: InvalidRequestSite::CliProfileInvalid
                    }
                })
            ));
        } else {
            assert!(matches!(
                config.insert_guest(name.to_owned(), GUEST_PROGRAM.to_owned(), arguments, vec![]),
                Err(Error::AgentRun {
                    reason: AgentRunError::InvalidRequest {
                        site: InvalidRequestSite::CliProfileInvalid
                    }
                })
            ));
        }
        refused += 1;
    }
    assert_eq!(refused, population);
    assert!(matches!(
        config.resolve_guest(LOCAL_TASK_PROFILE),
        Err(Error::AgentRun {
            reason: AgentRunError::InvalidRequest { site: InvalidRequestSite::CliProfileInvalid }
        })
    ));
}

#[tokio::test]
async fn absent_micro_vm_runner_refuses_without_process_fallback() {
    let scratch = tempfile::tempdir().expect("scratch");
    let path = scratch.path().join("repository");
    git2::Repository::init(&path).expect("repository");
    let path = path.canonicalize().expect("repository path");
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&path).expect("repository identity"),
            &path,
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let store = Arc::new(open_app_sql_store(scratch.path()).expect("store"));
    let leases = Arc::new(LeaseService::new(WORKERS, Arc::new(SystemLeaseClock)).expect("leases"));
    let mut launch = trusted_profile();
    launch.register_local_task_ref(TASK_REF.to_owned()).expect("task ref");
    let mut services = RunServices::new_isolated(
        scope,
        store,
        GitScheduler::new(Default::default()).unwrap(),
        leases,
        DEFAULT_RUN_CAPACITY,
        launch,
    )
    .expect("run services");
    assert!(matches!(
        services.select_runner(IsolationClass::MicroVm),
        Err(Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } })
    ));
    assert!(matches!(
        services.select_runner(IsolationClass::DirectProcess),
        Err(Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } })
    ));
    let reasons = [
        MicroVmRefusal::MissingGuestImage,
        MicroVmRefusal::InvalidGuestDigest,
        MicroVmRefusal::MissingKvm,
        MicroVmRefusal::MissingEntitlement,
    ];
    let mut surfaced = 0;
    for reason in reasons {
        services.set_micro_vm_refusal(Some(reason));
        assert!(matches!(
            services.effective_isolation_for(RunKind::LocalTask, None),
            Err(Error::AgentRun {
                reason: AgentRunError::IsolationUnavailable {
                    required,
                    micro_vm_refusal: Some(actual),
                },
            }) if required == "microVM" && actual == reason
        ));
        surfaced += 1;
    }
    assert!(surfaced > 0);
    assert_eq!(surfaced, reasons.len());
    let missing = scratch.path().join("missing-bundle");
    assert!(
        workspace_runtime::agent_run_microvm::MicroVmBundle::locate(&missing, scratch.path())
            .is_err()
    );
    let request = AgentRunRequest::new(
        AgentRunId::generate().expect("run ID"),
        path.to_str().expect("path UTF-8").to_owned(),
        RunKind::LocalTask,
        TASK_REF.to_owned(),
        IsolationClass::MicroVm,
        AgentRunInput::new(BoundedText::new("Run task".to_owned()).expect("instructions"), vec![])
            .expect("run input"),
    )
    .expect("request");
    assert!(matches!(
        services.submit(request).await,
        Err(Error::AgentRun { reason: AgentRunError::IsolationUnavailable { .. } })
    ));
}
