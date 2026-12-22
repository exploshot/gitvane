use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use shared_errors::{Error, Result};
use shared_types::provider::{
    ProviderAccountView, ProviderOAuthGrant, ProviderScopeProfile, ProviderSignInErrorCode,
    ProviderSignInFailure, ProviderSignInState, ProviderSignInStatus,
};
use tokio::sync::{Mutex, Notify, OwnedMutexGuard, oneshot};

use super::code::{AuthorizationRequest, CallbackOutcome, exchange_code};
use super::config::OAuthClientConfig;
use super::device::{DevicePoll, next_interval, poll_device_token, request_device_code};
use super::grant::GrantedToken;
use super::pkce::{ATTEMPT_ID_BYTES, random_hex};
use super::secret::OAuthSecret;
use crate::contract::identity::ProviderKind;
use crate::contract::time::{Clock, Sleeper, seconds_as_i64, seconds_as_u32};
use crate::transport::HttpTransport;

pub const MAX_ACTIVE_ATTEMPTS: usize = 4;
pub const MAX_RETAINED_ATTEMPTS: usize = 16;
pub const MAX_ATTEMPT_LIFETIME_SECONDS: u64 = 60 * 15;
pub const ATTEMPT_ID_CHARACTERS: usize = ATTEMPT_ID_BYTES * 2;
pub const READY_TIMEOUT: Duration = Duration::from_secs(15);
const BROWSER_LAUNCH_CHECK: Duration = Duration::from_millis(100);

pub const INVALID_ATTEMPT_ID: &str = "provider sign-in attempt identifier is invalid";
pub const UNKNOWN_ATTEMPT: &str = "provider sign-in attempt is unknown or already finished";
pub const ATTEMPT_NOT_DEVICE_CODE: &str = "provider sign-in attempt is not a device-code sign-in";
pub const ATTEMPT_ALREADY_TERMINAL: &str = "provider sign-in attempt has already finished";
pub const ATTEMPT_NO_VERIFICATION_URL: &str =
    "provider sign-in attempt has no verification page yet";

const MESSAGE_NOT_CONFIGURED: &str =
    "this build has no public OAuth client identifier for the provider";
pub const MESSAGE_BROWSER: &str = "the system browser could not be opened";
const MESSAGE_PROVIDER: &str = "the provider refused the sign-in request";
const MESSAGE_NETWORK: &str = "the provider could not be reached";
const MESSAGE_CALLBACK: &str = "the sign-in callback was rejected";
pub const MESSAGE_CANCELLED: &str = "the sign-in was cancelled";
const MESSAGE_EXPIRED: &str = "the sign-in request expired before it was approved";
const MESSAGE_DENIED: &str = "the sign-in request was denied";
const MESSAGE_LIMIT: &str = "too many sign-in attempts are already running";
const MESSAGE_ACCOUNT_IN_USE: &str =
    "This account is already signed in. Disconnect it before signing in again.";
const MESSAGE_UNKNOWN: &str = "the sign-in could not be completed";
const MESSAGE_SCOPES: &str = "the provider granted fewer permissions than GitVane requires";

pub type ConnectFuture<'a> = Pin<Box<dyn Future<Output = Result<ProviderAccountView>> + Send + 'a>>;
pub type BrowserExit = Pin<Box<dyn Future<Output = Result<()>> + Send>>;

pub trait BrowserOpener: Send + Sync {
    fn open(&self, url: &str) -> Result<BrowserExit>;
}

pub struct SignInCompletion {
    pub kind: ProviderKind,
    pub client_id: String,
    pub grant: ProviderOAuthGrant,
    pub scope_profile: ProviderScopeProfile,
    pub token: GrantedToken,
    pub publication: SignInPublication,
}

pub trait SignInSink: Send + Sync {
    fn connect(&self, completion: SignInCompletion) -> ConnectFuture<'_>;
}

pub struct SignInPublication {
    attempt: Arc<Attempt>,
}

pub struct SignInCommitGuard {
    attempt: Arc<Attempt>,
    _guard: OwnedMutexGuard<()>,
}

impl SignInPublication {
    pub async fn acquire(&self) -> Result<SignInCommitGuard> {
        let guard = Arc::clone(&self.attempt.publication_gate).lock_owned().await;
        if self.attempt.is_cancelled()
            || self.attempt.is_finished().await
            || self.attempt.publication_started.swap(true, Ordering::SeqCst)
        {
            return Err(Error::Validation { reason: MESSAGE_CANCELLED.to_owned() });
        }
        Ok(SignInCommitGuard { attempt: Arc::clone(&self.attempt), _guard: guard })
    }
}

impl SignInCommitGuard {
    pub async fn complete(self, account: ProviderAccountView) {
        self.attempt.connected(account).await;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct AttemptId(String);

impl AttemptId {
    pub fn generate() -> Result<Self> {
        Ok(Self(random_hex(ATTEMPT_ID_BYTES)?))
    }

    pub fn parse(raw: &str) -> Result<Self> {
        let acceptable = raw.len() == ATTEMPT_ID_CHARACTERS
            && raw
                .chars()
                .all(|character| character.is_ascii_digit() || matches!(character, 'a'..='f'));
        if !acceptable {
            return Err(Error::Validation { reason: INVALID_ATTEMPT_ID.to_owned() });
        }
        Ok(Self(raw.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

pub fn failure_message(code: ProviderSignInErrorCode) -> &'static str {
    match code {
        ProviderSignInErrorCode::NotConfigured => MESSAGE_NOT_CONFIGURED,
        ProviderSignInErrorCode::BrowserLaunchFailed => MESSAGE_BROWSER,
        ProviderSignInErrorCode::ProviderRejected => MESSAGE_PROVIDER,
        ProviderSignInErrorCode::Network => MESSAGE_NETWORK,
        ProviderSignInErrorCode::CallbackRejected => MESSAGE_CALLBACK,
        ProviderSignInErrorCode::Cancelled => MESSAGE_CANCELLED,
        ProviderSignInErrorCode::Expired => MESSAGE_EXPIRED,
        ProviderSignInErrorCode::Denied => MESSAGE_DENIED,
        ProviderSignInErrorCode::AttemptLimit => MESSAGE_LIMIT,
        ProviderSignInErrorCode::AccountInUse => MESSAGE_ACCOUNT_IN_USE,
        ProviderSignInErrorCode::Unknown => MESSAGE_UNKNOWN,
    }
}

pub fn failure(code: ProviderSignInErrorCode) -> ProviderSignInFailure {
    ProviderSignInFailure { code, message: failure_message(code).to_owned() }
}

pub fn classify(error: &Error) -> ProviderSignInFailure {
    let code = match error {
        Error::ProviderAccountInUse { .. } => ProviderSignInErrorCode::AccountInUse,
        Error::Transport { .. } => ProviderSignInErrorCode::Network,
        Error::Provider { .. }
        | Error::ProviderReconnectRequired { .. }
        | Error::ProviderAccountMismatch { .. }
        | Error::ProviderResponse { .. }
        | Error::ProviderRefused { .. }
        | Error::ProviderVersionBelowMinimum { .. }
        | Error::Authentication { .. } => ProviderSignInErrorCode::ProviderRejected,
        error if error.validation_reason().is_some() => ProviderSignInErrorCode::ProviderRejected,
        _ => ProviderSignInErrorCode::Unknown,
    };
    failure(code)
}

pub fn is_terminal(state: ProviderSignInState) -> bool {
    matches!(
        state,
        ProviderSignInState::Connected
            | ProviderSignInState::Cancelled
            | ProviderSignInState::Expired
            | ProviderSignInState::Denied
            | ProviderSignInState::Failed
    )
}

fn is_device_code_kind(kind: ProviderKind) -> bool {
    matches!(kind, ProviderKind::GitHub)
}

struct AttemptRecord {
    state: ProviderSignInState,
    verification_url: Option<String>,
    user_code: Option<String>,
    expires_at: Option<i64>,
    poll_interval_seconds: Option<u32>,
    account: Option<ProviderAccountView>,
    failure: Option<ProviderSignInFailure>,
}

struct PendingCallback {
    state: OAuthSecret,
    sender: oneshot::Sender<CallbackOutcome>,
}

struct Attempt {
    id: AttemptId,
    kind: ProviderKind,
    started_at: i64,
    cancelled: AtomicBool,
    publication_started: AtomicBool,
    publication_gate: Arc<Mutex<()>>,
    poll_gate: Mutex<()>,
    cancel: Notify,
    ready: Notify,
    settled: AtomicBool,
    settled_notify: Notify,
    record: Mutex<AttemptRecord>,
    pending: Mutex<Option<PendingCallback>>,
}

impl Attempt {
    fn new(id: AttemptId, kind: ProviderKind, started_at: i64) -> Self {
        Self {
            id,
            kind,
            started_at,
            cancelled: AtomicBool::new(false),
            publication_started: AtomicBool::new(false),
            publication_gate: Arc::new(Mutex::new(())),
            poll_gate: Mutex::new(()),
            cancel: Notify::new(),
            ready: Notify::new(),
            settled: AtomicBool::new(false),
            settled_notify: Notify::new(),
            record: Mutex::new(AttemptRecord {
                state: ProviderSignInState::Opening,
                verification_url: None,
                user_code: None,
                expires_at: None,
                poll_interval_seconds: None,
                account: None,
                failure: None,
            }),
            pending: Mutex::new(None),
        }
    }

    async fn snapshot(&self, clock: &dyn Clock) -> Result<ProviderSignInStatus> {
        let now = clock.unix_seconds()?;
        let record = self.record.lock().await;
        let expires_in_seconds =
            record.expires_at.map(|deadline| seconds_as_u32(deadline.saturating_sub(now)));
        Ok(ProviderSignInStatus {
            attempt_id: self.id.as_str().to_owned(),
            kind: self.kind,
            state: record.state,
            verification_url: record.verification_url.clone(),
            user_code: record.user_code.clone(),
            expires_in_seconds,
            poll_interval_seconds: record.poll_interval_seconds,
            account: record.account.clone(),
            failure: record.failure.clone(),
        })
    }

    async fn advance(&self, state: ProviderSignInState) {
        let mut record = self.record.lock().await;
        if is_terminal(record.state) {
            return;
        }
        record.state = state;
        self.ready.notify_waiters();
    }

    async fn note(&self, value: ProviderSignInFailure) {
        let mut record = self.record.lock().await;
        if is_terminal(record.state) {
            return;
        }
        record.failure = Some(value);
    }

    async fn finish(&self, state: ProviderSignInState, value: Option<ProviderSignInFailure>) {
        let mut record = self.record.lock().await;
        if is_terminal(record.state) {
            return;
        }
        record.state = state;
        self.ready.notify_waiters();
        record.failure = value;
    }

    async fn connected(&self, account: ProviderAccountView) {
        let mut record = self.record.lock().await;
        if is_terminal(record.state) {
            return;
        }
        record.state = ProviderSignInState::Connected;
        self.ready.notify_waiters();
        record.account = Some(account);
        record.failure = None;
    }

    async fn is_finished(&self) -> bool {
        is_terminal(self.record.lock().await.state)
    }

    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        self.cancel.notify_waiters();
        self.cancel.notify_one();
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    fn mark_settled(&self) {
        self.settled.store(true, Ordering::SeqCst);
        self.settled_notify.notify_waiters();
    }
}

pub struct SignInRegistry {
    transport: Arc<dyn HttpTransport>,
    opener: Arc<dyn BrowserOpener>,
    sleeper: Arc<dyn Sleeper>,
    clock: Arc<dyn Clock>,
    sink: Arc<dyn SignInSink>,
    attempts: Mutex<HashMap<String, Arc<Attempt>>>,
}

impl SignInRegistry {
    pub fn new(
        transport: Arc<dyn HttpTransport>,
        opener: Arc<dyn BrowserOpener>,
        sleeper: Arc<dyn Sleeper>,
        clock: Arc<dyn Clock>,
        sink: Arc<dyn SignInSink>,
    ) -> Self {
        Self { transport, opener, sleeper, clock, sink, attempts: Mutex::new(HashMap::new()) }
    }

    pub async fn begin(
        self: &Arc<Self>,
        kind: ProviderKind,
        scope_profile: ProviderScopeProfile,
    ) -> Result<ProviderSignInStatus> {
        let attempt =
            Arc::new(Attempt::new(AttemptId::generate()?, kind, self.clock.unix_seconds()?));
        self.admit(&attempt).await?;
        match OAuthClientConfig::resolve(kind) {
            Err(error) => {
                let code = match error {
                    Error::Validation { .. } => ProviderSignInErrorCode::ProviderRejected,
                    _ => ProviderSignInErrorCode::NotConfigured,
                };
                attempt.finish(ProviderSignInState::Failed, Some(failure(code))).await;
                attempt.mark_settled();
            }
            Ok(config) => {
                let registry = Arc::clone(self);
                let driven = Arc::clone(&attempt);
                tokio::spawn(async move {
                    registry.drive(driven, config, scope_profile).await;
                });
            }
        }
        attempt.snapshot(self.clock.as_ref()).await
    }

    pub async fn status(&self, raw: &str) -> Result<ProviderSignInStatus> {
        let attempt = self.lookup(raw).await?;
        attempt.snapshot(self.clock.as_ref()).await
    }

    pub async fn wait_until_ready(&self, raw: &str) -> Result<ProviderSignInStatus> {
        let attempt = self.lookup(raw).await?;
        let deadline = tokio::time::sleep(READY_TIMEOUT);
        tokio::pin!(deadline);
        loop {
            let notified = attempt.ready.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let status = attempt.snapshot(self.clock.as_ref()).await?;
            if status.state != ProviderSignInState::Opening {
                return Ok(status);
            }
            tokio::select! {
                _ = notified => {},
                _ = &mut deadline => return attempt.snapshot(self.clock.as_ref()).await,
            }
        }
    }

    pub async fn wait_until_settled(&self, raw: &str) -> Result<()> {
        let attempt = self.lookup(raw).await?;
        loop {
            let notified = attempt.settled_notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if attempt.settled.load(Ordering::SeqCst) {
                return Ok(());
            }
            notified.await;
        }
    }

    pub async fn cancel(&self, raw: &str) -> Result<ProviderSignInStatus> {
        let attempt = self.lookup(raw).await?;
        let _publication = attempt.publication_gate.lock().await;
        if attempt.publication_started.load(Ordering::SeqCst) || attempt.is_finished().await {
            return attempt.snapshot(self.clock.as_ref()).await;
        }
        let _poll = attempt.poll_gate.lock().await;
        attempt.cancel();
        attempt.pending.lock().await.take();
        attempt
            .finish(
                ProviderSignInState::Cancelled,
                Some(failure(ProviderSignInErrorCode::Cancelled)),
            )
            .await;
        attempt.snapshot(self.clock.as_ref()).await
    }

    pub async fn reopen_verification(&self, raw: &str) -> Result<()> {
        let attempt = self.lookup(raw).await?;
        if !is_device_code_kind(attempt.kind) {
            return Err(Error::Validation { reason: ATTEMPT_NOT_DEVICE_CODE.to_owned() });
        }
        let _poll = attempt.poll_gate.lock().await;
        if attempt.is_cancelled() || attempt.is_finished().await {
            return Err(Error::Validation { reason: ATTEMPT_ALREADY_TERMINAL.to_owned() });
        }
        let verification_url = attempt.record.lock().await.verification_url.clone();
        let verification_url = verification_url
            .ok_or_else(|| Error::Validation { reason: ATTEMPT_NO_VERIFICATION_URL.to_owned() })?;
        let mut launched = self.opener.open(&verification_url)?;
        drop(_poll);
        match tokio::time::timeout(BROWSER_LAUNCH_CHECK, &mut launched).await {
            Ok(result) => result,
            Err(_) => {
                tokio::spawn(async move {
                    if launched.await.is_err() {
                        attempt.note(failure(ProviderSignInErrorCode::BrowserLaunchFailed)).await;
                    }
                });
                Ok(())
            }
        }
    }

    pub async fn deliver_callback(&self, raw: &str) -> Result<()> {
        let outcome = super::code::parse_callback(raw)?;
        let (kind, delivered) = match &outcome {
            CallbackOutcome::Authorized(callback) => (callback.kind, callback.state.clone()),
            CallbackOutcome::Denied { kind, state } => (*kind, state.clone()),
        };
        let attempts: Vec<Arc<Attempt>> = self
            .attempts
            .lock()
            .await
            .values()
            .filter(|attempt| attempt.kind == kind)
            .map(Arc::clone)
            .collect();
        for attempt in attempts {
            let mut pending = attempt.pending.lock().await;
            let matched = match pending.as_ref() {
                Some(waiting) => secret_eq(waiting.state.expose(), &delivered),
                None => false,
            };
            if !matched {
                continue;
            }
            let waiting = pending.take().ok_or(Error::OAuthCallbackUnmatched)?;
            drop(pending);
            return match waiting.sender.send(outcome) {
                Ok(()) => Ok(()),
                Err(_) => Err(Error::OAuthCallbackUnmatched),
            };
        }
        Err(Error::OAuthCallbackUnmatched)
    }

    async fn admit(&self, attempt: &Arc<Attempt>) -> Result<()> {
        let mut attempts = self.attempts.lock().await;
        let mut active = 0usize;
        let mut finished: Vec<(i64, String)> = Vec::new();
        for (id, existing) in attempts.iter() {
            if is_terminal(existing.record.lock().await.state) {
                finished.push((existing.started_at, id.clone()));
            } else {
                active += 1;
            }
        }
        if active >= MAX_ACTIVE_ATTEMPTS {
            return Err(Error::Provider {
                provider: attempt.kind.label().to_owned(),
                detail: failure_message(ProviderSignInErrorCode::AttemptLimit).to_owned(),
            });
        }
        finished.sort();
        while attempts.len() + 1 > MAX_RETAINED_ATTEMPTS {
            match finished.first() {
                Some((_, id)) => {
                    attempts.remove(id);
                    finished.remove(0);
                }
                None => break,
            }
        }
        attempts.insert(attempt.id.as_str().to_owned(), Arc::clone(attempt));
        Ok(())
    }

    async fn lookup(&self, raw: &str) -> Result<Arc<Attempt>> {
        let id = AttemptId::parse(raw)?;
        let attempts = self.attempts.lock().await;
        match attempts.get(id.as_str()) {
            Some(attempt) => Ok(Arc::clone(attempt)),
            None => Err(Error::Validation { reason: UNKNOWN_ATTEMPT.to_owned() }),
        }
    }

    async fn drive(
        self: Arc<Self>,
        attempt: Arc<Attempt>,
        config: OAuthClientConfig,
        scope_profile: ProviderScopeProfile,
    ) {
        let outcome = match config.kind() {
            ProviderKind::GitHub => self.drive_device(&attempt, &config, scope_profile).await,
            ProviderKind::GitLab => self.drive_code(&attempt, &config, scope_profile).await,
            ProviderKind::Forgejo => Err(super::config::unsupported_sign_in()),
        };
        if let Err(error) = outcome {
            attempt.finish(ProviderSignInState::Failed, Some(classify(&error))).await;
        }
        attempt.mark_settled();
    }

    async fn drive_device(
        &self,
        attempt: &Arc<Attempt>,
        config: &OAuthClientConfig,
        scope_profile: ProviderScopeProfile,
    ) -> Result<()> {
        let scopes = config.scopes(scope_profile);
        let authorization =
            request_device_code(&self.transport, config.client_id(), &scopes).await?;
        if attempt.is_cancelled() {
            return Ok(());
        }
        let deadline = self
            .clock
            .unix_seconds()?
            .saturating_add(seconds_as_i64(authorization.expires_in_seconds));
        {
            let mut record = attempt.record.lock().await;
            if is_terminal(record.state) {
                return Ok(());
            }
            record.state = ProviderSignInState::Waiting;
            attempt.ready.notify_waiters();
            record.verification_url = Some(authorization.verification_url.clone());
            record.user_code = Some(authorization.user_code.clone());
            record.expires_at = Some(deadline);
            record.poll_interval_seconds =
                Some(seconds_as_u32(seconds_as_i64(authorization.interval_seconds)));
        }
        match self.opener.open(&authorization.verification_url) {
            Ok(launched) => {
                let attempt = Arc::clone(attempt);
                tokio::spawn(async move {
                    if launched.await.is_err() {
                        attempt.note(failure(ProviderSignInErrorCode::BrowserLaunchFailed)).await;
                    }
                });
            }
            Err(_) => attempt.note(failure(ProviderSignInErrorCode::BrowserLaunchFailed)).await,
        }
        let mut interval = authorization.interval_seconds;
        loop {
            let remaining = deadline.saturating_sub(self.clock.unix_seconds()?).max(0) as u64;
            if !self.wait(attempt, Duration::from_secs(interval.min(remaining))).await {
                return Ok(());
            }
            if self.clock.unix_seconds()? >= deadline {
                attempt
                    .finish(
                        ProviderSignInState::Expired,
                        Some(failure(ProviderSignInErrorCode::Expired)),
                    )
                    .await;
                return Ok(());
            }
            let _poll = attempt.poll_gate.lock().await;
            if attempt.is_cancelled() {
                return Ok(());
            }
            let response = tokio::select! {
                biased;
                () = attempt.cancel.notified() => return Ok(()),
                response = poll_device_token(&self.transport, config.client_id(), &authorization.device_code) => response,
            };
            if attempt.is_cancelled() {
                return Ok(());
            }
            match response? {
                DevicePoll::Pending => {}
                DevicePoll::SlowDown => {
                    interval = next_interval(interval);
                    attempt.record.lock().await.poll_interval_seconds =
                        Some(seconds_as_u32(seconds_as_i64(interval)));
                }
                DevicePoll::Denied => {
                    attempt
                        .finish(
                            ProviderSignInState::Denied,
                            Some(failure(ProviderSignInErrorCode::Denied)),
                        )
                        .await;
                    return Ok(());
                }
                DevicePoll::Expired => {
                    attempt
                        .finish(
                            ProviderSignInState::Expired,
                            Some(failure(ProviderSignInErrorCode::Expired)),
                        )
                        .await;
                    return Ok(());
                }
                DevicePoll::Granted(token) => {
                    drop(_poll);
                    return self.complete(attempt, config, scope_profile, *token, &scopes).await;
                }
            }
        }
    }

    async fn drive_code(
        &self,
        attempt: &Arc<Attempt>,
        config: &OAuthClientConfig,
        scope_profile: ProviderScopeProfile,
    ) -> Result<()> {
        let scopes = config.scopes(scope_profile);
        let request = AuthorizationRequest::build(config.client_id(), &scopes)?;
        let authorize_url = request.url().to_string();
        let (sender, receiver) = oneshot::channel();
        let (state, verifier) = request.into_parts();
        let deadline =
            self.clock.unix_seconds()?.saturating_add(seconds_as_i64(MAX_ATTEMPT_LIFETIME_SECONDS));
        let _poll = attempt.poll_gate.lock().await;
        if attempt.is_cancelled() {
            return Ok(());
        }
        {
            let mut record = attempt.record.lock().await;
            if is_terminal(record.state) {
                return Ok(());
            }
            record.expires_at = Some(deadline);
        }
        *attempt.pending.lock().await = Some(PendingCallback { state, sender });
        if attempt.is_cancelled() {
            attempt.pending.lock().await.take();
            return Ok(());
        }
        let launched = match self.opener.open(&authorize_url) {
            Ok(launched) => launched,
            Err(_) => {
                attempt.pending.lock().await.take();
                attempt
                    .finish(
                        ProviderSignInState::Failed,
                        Some(failure(ProviderSignInErrorCode::BrowserLaunchFailed)),
                    )
                    .await;
                return Ok(());
            }
        };
        attempt.advance(ProviderSignInState::Waiting).await;
        drop(_poll);
        let callback = self.await_callback(attempt, receiver);
        tokio::pin!(callback);
        let outcome = tokio::select! {
            biased;
            outcome = &mut callback => outcome,
            result = launched => {
                if result.is_err() && attempt.pending.lock().await.take().is_some() {
                    attempt
                        .finish(
                            ProviderSignInState::Failed,
                            Some(failure(ProviderSignInErrorCode::BrowserLaunchFailed)),
                        )
                        .await;
                    return Ok(());
                }
                callback.await
            }
        };
        attempt.pending.lock().await.take();
        let callback = match outcome {
            CallbackDelivery::Cancelled => return Ok(()),
            CallbackDelivery::Expired => {
                attempt
                    .finish(
                        ProviderSignInState::Expired,
                        Some(failure(ProviderSignInErrorCode::Expired)),
                    )
                    .await;
                return Ok(());
            }
            CallbackDelivery::Rejected => {
                attempt
                    .finish(
                        ProviderSignInState::Failed,
                        Some(failure(ProviderSignInErrorCode::CallbackRejected)),
                    )
                    .await;
                return Ok(());
            }
            CallbackDelivery::Denied => {
                attempt
                    .finish(
                        ProviderSignInState::Denied,
                        Some(failure(ProviderSignInErrorCode::Denied)),
                    )
                    .await;
                return Ok(());
            }
            CallbackDelivery::Authorized(callback) => callback,
        };
        attempt.advance(ProviderSignInState::Exchanging).await;
        let token =
            exchange_code(&self.transport, config.client_id(), &callback, &verifier).await?;
        drop(verifier);
        self.complete(attempt, config, scope_profile, token, &scopes).await
    }

    async fn await_callback(
        &self,
        attempt: &Arc<Attempt>,
        receiver: oneshot::Receiver<CallbackOutcome>,
    ) -> CallbackDelivery {
        let lifetime = Duration::from_secs(MAX_ATTEMPT_LIFETIME_SECONDS);
        if attempt.is_cancelled() {
            return CallbackDelivery::Cancelled;
        }
        tokio::select! {
            biased;
            () = attempt.cancel.notified() => CallbackDelivery::Cancelled,
            delivered = receiver => match delivered {
                Ok(CallbackOutcome::Authorized(callback)) => {
                    CallbackDelivery::Authorized(callback.code)
                }
                Ok(CallbackOutcome::Denied { .. }) => CallbackDelivery::Denied,
                Err(_) => CallbackDelivery::Rejected,
            },
            () = self.sleeper.sleep(lifetime) => CallbackDelivery::Expired,
        }
    }

    async fn wait(&self, attempt: &Arc<Attempt>, duration: Duration) -> bool {
        if attempt.is_cancelled() || attempt.is_finished().await {
            return false;
        }
        tokio::select! {
            biased;
            () = attempt.cancel.notified() => false,
            () = self.sleeper.sleep(duration) => !attempt.is_cancelled(),
        }
    }

    async fn complete(
        &self,
        attempt: &Arc<Attempt>,
        config: &OAuthClientConfig,
        scope_profile: ProviderScopeProfile,
        token: GrantedToken,
        scopes: &[String],
    ) -> Result<()> {
        if attempt.is_cancelled() {
            return Ok(());
        }
        if !token.grants(scopes) {
            attempt
                .finish(
                    ProviderSignInState::Failed,
                    Some(ProviderSignInFailure {
                        code: ProviderSignInErrorCode::ProviderRejected,
                        message: MESSAGE_SCOPES.to_owned(),
                    }),
                )
                .await;
            return Ok(());
        }
        attempt.advance(ProviderSignInState::Exchanging).await;
        let account = self
            .sink
            .connect(SignInCompletion {
                kind: config.kind(),
                client_id: config.client_id().to_owned(),
                grant: config.grant(),
                scope_profile,
                token,
                publication: SignInPublication { attempt: Arc::clone(attempt) },
            })
            .await?;
        if attempt.is_cancelled() {
            return Ok(());
        }
        let record = attempt.record.lock().await;
        if record.state != ProviderSignInState::Connected
            || record.account.as_ref().map(|value| &value.connection_id)
                != Some(&account.connection_id)
        {
            return Err(Error::Ipc {
                detail: "provider sign-in sink returned without publishing its result".to_owned(),
            });
        }
        Ok(())
    }
}

enum CallbackDelivery {
    Authorized(String),
    Denied,
    Cancelled,
    Expired,
    Rejected,
}

fn secret_eq(left: &str, right: &str) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0u8;
    for (first, second) in left.as_bytes().iter().zip(right.as_bytes()) {
        difference |= first ^ second;
    }
    difference == 0
}
