use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use shared_errors::Error;
use shared_types::gitvane_account::{
    GitVaneAccountStatus, GitVaneConnectionState, GitVaneEnrollmentPoll,
};
use tokio::time::Instant;
use workspace_runtime::gitvane_account::{
    AccountRelay, AttemptCredential, EnrolledAttempt, GitVaneAccountService, RelayFuture,
};

const DEVICE_ID: &str = "dev-0001";
const INTERVAL_SECONDS: u32 = 5;
const EXPIRES_SECONDS: u32 = 600;

struct FakeRelay {
    script: Mutex<VecDeque<GitVaneEnrollmentPoll>>,
    polled_at: Mutex<Vec<Instant>>,
    connected: AtomicBool,
    started: Instant,
}

fn status(state: GitVaneConnectionState, device_id: Option<&str>) -> GitVaneAccountStatus {
    GitVaneAccountStatus {
        state,
        device_id: device_id.map(str::to_owned),
        enrollment: None,
        endpoint: None,
    }
}

impl AccountRelay for FakeRelay {
    fn enroll(&self) -> RelayFuture<'_, EnrolledAttempt> {
        Box::pin(async move {
            Ok(EnrolledAttempt {
                credential: AttemptCredential::new("fixture-device-code".to_owned()),
                user_code: "ABCD-EFGH".to_owned(),
                verification_url: "https://relay.example/link".to_owned(),
                expires_in_seconds: EXPIRES_SECONDS,
                poll_interval_seconds: INTERVAL_SECONDS,
            })
        })
    }

    fn poll<'a>(
        &'a self,
        _credential: &'a AttemptCredential,
    ) -> RelayFuture<'a, GitVaneEnrollmentPoll> {
        Box::pin(async move {
            self.polled_at.lock().unwrap().push(Instant::now());
            let next = self.script.lock().unwrap().pop_front().unwrap();
            if matches!(next, GitVaneEnrollmentPoll::Approved { .. }) {
                self.connected.store(true, Ordering::SeqCst);
            }
            Ok(next)
        })
    }

    fn status(&self) -> RelayFuture<'_, GitVaneAccountStatus> {
        Box::pin(async move {
            Ok(if self.connected.load(Ordering::SeqCst) {
                status(GitVaneConnectionState::Connected, Some(DEVICE_ID))
            } else {
                status(GitVaneConnectionState::Disconnected, None)
            })
        })
    }

    fn local_status(&self) -> shared_errors::Result<GitVaneAccountStatus> {
        Ok(status(GitVaneConnectionState::Disconnected, None))
    }
    fn watch(
        &self,
        _: tokio::sync::broadcast::Sender<workspace_runtime::gitvane_account::WatchHint>,
    ) -> RelayFuture<'_, Box<dyn workspace_runtime::gitvane_account::AccountWatch>> {
        Box::pin(async { panic!("watch not used by enrollment tests") })
    }

    fn disconnect(&self) -> RelayFuture<'_, ()> {
        Box::pin(async move {
            self.connected.store(false, Ordering::SeqCst);
            Ok(())
        })
    }
}

#[tokio::test(start_paused = true)]
async fn connect_polls_with_backoff_then_reports_and_disconnects() {
    let relay = Arc::new(FakeRelay {
        script: Mutex::new(VecDeque::from([
            GitVaneEnrollmentPoll::Pending,
            GitVaneEnrollmentPoll::SlowDown,
            GitVaneEnrollmentPoll::Approved { device_id: DEVICE_ID.to_owned() },
        ])),
        polled_at: Mutex::new(Vec::new()),
        connected: AtomicBool::new(false),
        started: Instant::now(),
    });
    let service = GitVaneAccountService::new(relay.clone());

    let enrollment = service.begin().await.unwrap();
    assert_eq!(enrollment.user_code, "ABCD-EFGH");
    assert!(matches!(service.begin().await, Err(Error::GitVaneAccountBusy)));
    let pending = service.status().await.unwrap();
    assert_eq!(pending.state, GitVaneConnectionState::Pending);
    assert_eq!(pending.enrollment.unwrap().attempt_id, enrollment.attempt_id);

    tokio::time::sleep(Duration::from_secs(60)).await;

    let offsets: Vec<u64> = relay
        .polled_at
        .lock()
        .unwrap()
        .iter()
        .map(|at| at.duration_since(relay.started).as_secs())
        .collect();
    assert_eq!(offsets, [5, 10, 20]);
    let connected = service.status().await.unwrap();
    assert_eq!(connected.state, GitVaneConnectionState::Connected);
    assert_eq!(connected.device_id.as_deref(), Some(DEVICE_ID));

    service.disconnect().await.unwrap();
    assert_eq!(service.status().await.unwrap().state, GitVaneConnectionState::Disconnected);
}
