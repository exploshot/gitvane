use shared_errors::{AgentRunError, Error, LfsDownloadRefusal, MicroVmRefusal};
use shared_types::ipc_refusal::{IpcAgentRunRefusal, IpcLfsDownloadRefusal, IpcRefusal, refusal};
use shared_types::remote_protocol::RpcTypedFailure;

#[test]
fn failed_flow_runs_keep_their_code_and_typed_refusal() {
    let expected = IpcRefusal::FlowAgentRunFailed;
    let check = |failure: &str| {
        let error = Error::Flow {
            reason: shared_errors::FlowRejection::AgentRunFailed {
                run_id: "0123456789abcdef0123456789abcdef".to_owned(),
                failure: failure.to_owned(),
            },
        };
        assert_eq!(error.code(), "flow_agent_run_failed");
        assert_eq!(refusal(&error), Some(expected.clone()));
        assert!(expected.matches_code(error.code()));
        let typed = RpcTypedFailure::from_error(&error).expect("typed flow failure");
        let wire = serde_json::to_value(&typed).expect("flow failure wire");
        assert_eq!(wire["code"], error.code());
        let decoded: RpcTypedFailure = serde_json::from_value(wire).expect("decoded flow failure");
        assert_eq!(decoded.refusal(), Some(&expected));
    };
    check("idleWithoutResult");
    check("runnerExitCode: 1; failedStep=worktreeCleanup");
    assert!(!expected.matches_code("flow_execution_unavailable"));
    assert!(
        refusal(&Error::Flow { reason: shared_errors::FlowRejection::ExecutionUnavailable })
            .is_none()
    );
    assert!(
        !IpcRefusal::AgentRun { reason: IpcAgentRunRefusal::RunFailed, micro_vm_refusal: None }
            .matches_code("flow_agent_run_failed")
    );
}

const MICRO_VM_ISOLATION: &str = "MicroVm";

fn micro_vm_isolation_error(reason: Option<MicroVmRefusal>) -> Error {
    Error::AgentRun {
        reason: AgentRunError::IsolationUnavailable {
            required: MICRO_VM_ISOLATION.into(),
            micro_vm_refusal: reason,
        },
    }
}

#[test]
fn micro_vm_isolation_refusal_reason_crosses_ipc_and_daemon_protocol() {
    let reasons = [
        MicroVmRefusal::MissingGuestImage,
        MicroVmRefusal::InvalidGuestDigest,
        MicroVmRefusal::MissingKvm,
        MicroVmRefusal::MissingEntitlement,
    ];
    let mut carried = 0;
    for reason in reasons {
        let error = micro_vm_isolation_error(Some(reason));
        let expected = IpcRefusal::AgentRun {
            reason: IpcAgentRunRefusal::IsolationUnavailable,
            micro_vm_refusal: Some(reason),
        };
        assert_eq!(refusal(&error), Some(expected.clone()));
        assert_eq!(
            serde_json::to_value(&expected).expect("encoded refusal")["microVmRefusal"],
            serde_json::to_value(reason).expect("encoded reason")
        );
        assert!(error.to_string().ends_with(&reason.to_string()));
        let typed = RpcTypedFailure::from_error(&error).expect("typed failure");
        let wire = serde_json::to_string(&typed).expect("typed wire");
        let decoded: RpcTypedFailure = serde_json::from_str(&wire).expect("decoded typed failure");
        assert_eq!(decoded.refusal(), Some(&expected));
        carried += 1;
    }
    assert!(carried > 0);
    assert_eq!(carried, reasons.len());
}

#[test]
fn lfs_download_refusal_crosses_ipc_with_its_host_and_no_free_text() {
    let reasons = [
        LfsDownloadRefusal::EndpointNotHttps,
        LfsDownloadRefusal::EndpointInvalid,
        LfsDownloadRefusal::RepositoryNamesOtherServer,
        LfsDownloadRefusal::SshNeedsAccount,
        LfsDownloadRefusal::NoRemote,
        LfsDownloadRefusal::NotAPointer,
        LfsDownloadRefusal::TooLarge,
        LfsDownloadRefusal::NotOnServer,
        LfsDownloadRefusal::SignInRefused,
        LfsDownloadRefusal::AccessRefused,
        LfsDownloadRefusal::RateLimited,
        LfsDownloadRefusal::AnswerInvalid,
        LfsDownloadRefusal::StorageAddressRefused,
        LfsDownloadRefusal::StorageHeadersRefused,
        LfsDownloadRefusal::StorageRefused,
        LfsDownloadRefusal::ContentMismatch,
        LfsDownloadRefusal::TimedOut,
        LfsDownloadRefusal::Unreachable,
        LfsDownloadRefusal::AlreadyRunning,
        LfsDownloadRefusal::TooManyWaiting,
        LfsDownloadRefusal::StoreUnsafe,
        LfsDownloadRefusal::StoreFull,
        LfsDownloadRefusal::RemoteWorkspace,
    ];
    assert!(reasons.len() >= 23);
    let mut carried = 0;
    for reason in reasons {
        let error = Error::LfsDownload { host: Some("storage.example.test".to_owned()), reason };
        let expected_code: IpcLfsDownloadRefusal = (&reason).into();
        let expected = IpcRefusal::LfsDownload {
            host: Some("storage.example.test".to_owned()),
            reason: expected_code,
        };
        assert_eq!(refusal(&error), Some(expected.clone()));
        assert!(expected.matches_code(error.code()));
        let typed = RpcTypedFailure::from_error(&error).expect("typed lfs download failure");
        let wire = serde_json::to_value(&typed).expect("lfs download failure wire");
        assert_eq!(wire["code"], error.code());
        let decoded: RpcTypedFailure = serde_json::from_value(wire).expect("decoded lfs failure");
        assert_eq!(decoded.refusal(), Some(&expected));
        carried += 1;
    }
    assert_eq!(carried, reasons.len());
    let hostless = Error::LfsDownload { host: None, reason: LfsDownloadRefusal::NotOnServer };
    assert_eq!(
        refusal(&hostless),
        Some(IpcRefusal::LfsDownload { host: None, reason: IpcLfsDownloadRefusal::NotOnServer })
    );
}

#[test]
fn merge_index_detail_crosses_ipc_and_missing_legacy_detail_decodes() {
    let detail = shared_errors::MergeRecoveryIndexPath {
        actual: Some("/repository/alternate-index".into()),
        expected: "/repository/.git/index".into(),
    };
    let error = Error::MergeRecovery {
        reason: shared_errors::MergeRecoveryRejection::UnsupportedState {
            index_path: Some(detail.clone()),
        },
    };
    let typed = RpcTypedFailure::from_error(&error).unwrap();
    let wire = serde_json::to_value(&typed).unwrap();
    assert_eq!(wire["refusal"]["indexPath"]["actual"], "/repository/alternate-index");
    let decoded: RpcTypedFailure = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(decoded.refusal(), Some(&IpcRefusal::MergeRecovery { index_path: Some(detail) }));
    let mut old = wire;
    old["refusal"].as_object_mut().unwrap().remove("indexPath");
    let decoded: RpcTypedFailure = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(decoded.refusal(), Some(&IpcRefusal::MergeRecovery { index_path: None }));
    old.as_object_mut().unwrap().remove("refusal");
    let decoded: RpcTypedFailure = serde_json::from_value(old).unwrap();
    assert_eq!(decoded.refusal(), None);
}
