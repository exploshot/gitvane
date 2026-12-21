use std::thread::sleep;

use gitvane_gpui::jobs::{BackgroundJobs, JobOutcome};
use gitvane_gpui::theme;
use gpui::{AppContext, TestAppContext};

const LABEL: &str = "Loading working tree";

#[gpui::test]
fn a_routine_job_shows_only_once_it_outlasts_the_threshold(cx: &mut TestAppContext) {
    let jobs = cx.new(|_| BackgroundJobs::new());
    let quick = jobs.update(cx, |jobs, cx| jobs.start_routine(LABEL, cx));
    assert_eq!(jobs.read_with(cx, |jobs, _| jobs.running().count()), 0);
    let finished = jobs.update(cx, |jobs, cx| jobs.finish(quick, JobOutcome::Finished, cx));
    assert!(finished.is_ok());
    assert_eq!(jobs.read_with(cx, |jobs, _| jobs.finished().len()), 0);
    assert!(!jobs.read_with(cx, |jobs, _| jobs.visible()));

    let slow = jobs.update(cx, |jobs, cx| jobs.start_routine(LABEL, cx));
    sleep(theme::JOB_ROUTINE_VISIBLE_AFTER);
    assert_eq!(jobs.read_with(cx, |jobs, _| jobs.running().count()), 1);
    let finished = jobs.update(cx, |jobs, cx| jobs.finish(slow, JobOutcome::Finished, cx));
    assert!(finished.is_ok());
    assert_eq!(jobs.read_with(cx, |jobs, _| jobs.finished().len()), 1);
}

#[gpui::test]
fn a_failed_routine_job_stays_listed_even_when_quick(cx: &mut TestAppContext) {
    let jobs = cx.new(|_| BackgroundJobs::new());
    let quick = jobs.update(cx, |jobs, cx| jobs.start_routine(LABEL, cx));
    let finished = jobs.update(cx, |jobs, cx| jobs.finish(quick, JobOutcome::Failed, cx));
    assert!(finished.is_ok());
    assert_eq!(jobs.read_with(cx, |jobs, _| jobs.finished().len()), 1);
}

#[gpui::test]
fn superseded_local_and_remote_jobs_disappear_without_messages_or_toasts(cx: &mut TestAppContext) {
    use gitvane_core::remote_routing::settle_response;
    use gitvane_gpui::jobs::{is_superseded, track};
    use gitvane_gpui::messages::MessageCentre;
    use shared_errors::{Error, JobCancellationCause};
    use shared_types::remote_protocol::{
        JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId,
        RemoteSessionId, RequestId, RpcErrorResponse, RpcFailure, RpcFailureCode, RpcResponse,
        RpcTypedFailure,
    };

    let local = Error::JobCancelled {
        query_key: LABEL.to_owned(),
        sequence: 1,
        reason: "superseded by a newer request".to_owned(),
        cause: JobCancellationCause::SupersededByNewerRequest,
    };
    let remote = settle_response(RpcResponse::Failure(RpcErrorResponse {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: RemoteSessionId::try_from("session-00000001".to_owned()).expect("session"),
        incarnation: RemoteIncarnationId::try_from("incarnation-00001".to_owned())
            .expect("incarnation"),
        id: RequestId::new(1).expect("request"),
        grant_id: RemoteGrantId::try_from("grant-0000000001".to_owned()).expect("grant"),
        error: RpcFailure {
            code: RpcFailureCode::ExecutionFailed,
            message: ProtocolText::try_from("refused error (job_superseded)".to_owned())
                .expect("diagnostic"),
            data: None,
            typed: Some(Box::new(RpcTypedFailure::from_error(&local).expect("typed cancellation"))),
            git_exit: None,
        },
    }))
    .expect_err("remote cancellation");
    let jobs = cx.new(|_| BackgroundJobs::new());
    let messages = cx.new(|_| MessageCentre::new());
    for error in [local, remote] {
        let before = jobs.read_with(cx, |jobs, _| jobs.started_count());
        let app = cx.to_async();
        let mut tracking_app = app.clone();
        let result = cx.foreground_executor().block_test(track(
            &jobs,
            &messages,
            LABEL,
            async {
                assert_eq!(jobs.read_with(&app, |jobs, _| jobs.active_count()), 1);
                Err::<(), _>(error)
            },
            &mut tracking_app,
        ));
        let error = result.expect_err("cancelled job");
        assert!(is_superseded(&error));
        assert_eq!(jobs.read_with(cx, |jobs, _| jobs.started_count()), before + 1);
        assert_eq!(jobs.read_with(cx, |jobs, _| jobs.active_count()), 0);
        assert_eq!(jobs.read_with(cx, |jobs, _| jobs.finished().len()), 0);
        assert_eq!(messages.read_with(cx, |messages, _| messages.entries().len()), 0);
        assert_eq!(messages.read_with(cx, |messages, _| messages.toast_summaries().len()), 0);
    }
    let app = cx.to_async();
    let mut tracking_app = app.clone();
    let result = cx.foreground_executor().block_test(track(
        &jobs,
        &messages,
        LABEL,
        async {
            Err::<(), _>(Error::Git { operation: "status", detail: "real failure".to_owned() })
        },
        &mut tracking_app,
    ));
    assert!(result.is_err());
    assert_eq!(jobs.read_with(cx, |jobs, _| jobs.finished().len()), 1);
    assert_eq!(jobs.read_with(cx, |jobs, _| jobs.finished()[0].outcome), JobOutcome::Failed);
}
