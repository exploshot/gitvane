use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use shared_types::gitvane_account::{
    GitVaneAccountStatus, GitVaneConnectionState, GitVaneEnrollmentPoll,
};
use tokio::time::timeout;
use workspace_runtime::gitvane_account::{
    AccountRelay, AttemptCredential, EnrolledAttempt, GitVaneAccountService, RelayFuture,
};

const ABANDON_AFTER: Duration = Duration::from_millis(10);

struct HangingThenReadyRelay {
    hang_next: AtomicBool,
}

impl AccountRelay for HangingThenReadyRelay {
    fn enroll(&self) -> RelayFuture<'_, EnrolledAttempt> {
        Box::pin(async move {
            if self.hang_next.swap(false, Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            Ok(EnrolledAttempt {
                credential: AttemptCredential::new("fixture-device-code".to_owned()),
                user_code: "ABCD-EFGH".to_owned(),
                verification_url: "https://relay.example/link".to_owned(),
                expires_in_seconds: 600,
                poll_interval_seconds: 5,
            })
        })
    }

    fn poll<'a>(
        &'a self,
        _credential: &'a AttemptCredential,
    ) -> RelayFuture<'a, GitVaneEnrollmentPoll> {
        Box::pin(async move { Ok(GitVaneEnrollmentPoll::Pending) })
    }

    fn status(&self) -> RelayFuture<'_, GitVaneAccountStatus> {
        Box::pin(async move {
            Ok(GitVaneAccountStatus {
                state: GitVaneConnectionState::Disconnected,
                device_id: None,
                enrollment: None,
                endpoint: None,
            })
        })
    }

    fn local_status(&self) -> shared_errors::Result<GitVaneAccountStatus> {
        Ok(workspace_runtime::gitvane_account::account_status(
            GitVaneConnectionState::Disconnected,
            None,
        ))
    }
    fn watch(&self) -> RelayFuture<'_, Box<dyn workspace_runtime::gitvane_account::AccountWatch>> {
        Box::pin(async { panic!("watch not used by enrollment tests") })
    }

    fn disconnect(&self) -> RelayFuture<'_, ()> {
        Box::pin(async move { Ok(()) })
    }
}

#[tokio::test(start_paused = true)]
async fn dropped_begin_future_leaves_connect_usable() {
    let service = GitVaneAccountService::new(Arc::new(HangingThenReadyRelay {
        hang_next: AtomicBool::new(true),
    }));

    assert!(timeout(ABANDON_AFTER, service.begin()).await.is_err());

    assert!(service.begin().await.is_ok());
}
