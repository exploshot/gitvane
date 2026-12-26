use super::*;

const JSON_CONTENT_TYPE: &str = "application/json";
const GITHUB_ACCEPT: &str = "application/vnd.github+json";
const GITHUB_VERSION: &str = "2022-11-28";
const GITHUB_PERMIT_CLOSED: &str = "provider request concurrency limiter is closed";
const RATE_LIMIT_COOLOFF_ACTIVE: &str = "the provider rate limit is in cool-off";
const BACKGROUND_RESERVE_ACTIVE: &str =
    "the remaining provider budget is reserved for interactive requests until it resets";
const TRANSPORT_PROVIDER: &str = "transport";
const OVERSIZED_RESPONSE: &str = "provider response exceeds its size limit";
const INVALID_JSON_RESPONSE: &str = "provider response is not valid JSON";
const JSON_CATEGORY_IO: &str = "io";
const JSON_CATEGORY_SYNTAX: &str = "syntax";
const JSON_CATEGORY_DATA: &str = "data";
const JSON_CATEGORY_EOF: &str = "eof";
const HEADER_DIAGNOSTICS_PREFIX: &str = "; header diagnostics: ";
const HEADER_DIAGNOSTICS_JOIN: &str = ", ";
const READ_POST_COMMIT_FAULT: &str =
    "the response was received but the rate-limit ledger could not record it";
const POST_COMMIT_FAULT_PREFIX: &str = "; post-commit fault: ";
const TRANSPORT_OPERATION: &str = "transport";
const REFUSED_MARKER: &str = "connection refused";
const REQUEST_TOO_LARGE: &str = "provider request exceeds its size limit";
const GITHUB_SSO_HEADER: &str = "x-github-sso";
const GITHUB_SSO_REQUIRED: &str = "required;";
const GITHUB_SSO_ADDRESS: &str = "url=";
const GITHUB_APP_BLOCK_MARKER: &str = "OAuth App access restrictions";
const GITHUB_APP_BLOCKED: &str = "this organisation blocks OAuth apps; ask one of its owners to \
     approve GitVane under third-party access, or connect with a personal access token";
const GITHUB_HOST: &str = "github.com";
const SECURE_SCHEME: &str = "https";

impl ApiClient {
    pub(super) async fn request(
        &self,
        method: Method,
        url: Url,
        body: Option<Vec<u8>>,
    ) -> Result<HttpResponse> {
        self.request_expecting(method, url, body, BodyExpectation::Json).await
    }

    pub(super) async fn request_expecting(
        &self,
        method: Method,
        url: Url,
        body: Option<Vec<u8>>,
        expectation: BodyExpectation,
    ) -> Result<HttpResponse> {
        self.attempt_response(method, url, body, &HeaderMap::new(), expectation).await
    }

    pub(super) async fn attempt_response(
        &self,
        method: Method,
        url: Url,
        body: Option<Vec<u8>>,
        conditional: &HeaderMap,
        expectation: BodyExpectation,
    ) -> Result<HttpResponse> {
        let plan = AttemptPlan::standard(method.clone());
        let attempted = self
            .attempt_classified(method, plan, url, body, conditional, expectation)
            .await
            .map_err(|refused| refused.error)?;
        match attempted.post_commit_fault {
            Some(fault) => {
                Err(read_post_commit_fault(self.scope().instance().kind().label(), &fault))
            }
            None => Ok(attempted.response),
        }
    }

    pub(super) async fn attempt(
        &self,
        method: Method,
        url: Url,
        body: Option<Vec<u8>>,
        expectation: BodyExpectation,
    ) -> std::result::Result<Attempted, RefusedCall> {
        let plan = AttemptPlan::standard(method.clone());
        self.attempt_classified(method, plan, url, body, &HeaderMap::new(), expectation).await
    }

    pub(super) async fn attempt_classified(
        &self,
        method: Method,
        plan: AttemptPlan,
        url: Url,
        body: Option<Vec<u8>>,
        conditional: &HeaderMap,
        expectation: BodyExpectation,
    ) -> std::result::Result<Attempted, RefusedCall> {
        let validator_sent = !conditional.is_empty();
        let mut schedule =
            RetrySchedule::new(plan.policy, self.sleeper.clone(), self.jitter.clone());
        let provider = self.scope().instance().kind().label().to_string();
        let mut delivery = WriteDelivery::NeverSent;
        let route = ApiRoute::parse(self.scope().instance(), &url)
            .map_err(|error| refused(error, delivery))?;
        let call_started = self.clock.now().map_err(|error| refused(error, delivery))?;
        let mut elapsed_watermark: u64 = 0;
        let mut rate_limited_kind: Option<RateLimitKind> = None;
        let mut observed_reset_at: Option<i64> = None;
        let operation = route.endpoint_template();
        let call = self.call(plan.graphql_operation);
        loop {
            let now = self.clock.now().map_err(|error| refused(error, delivery))?;
            let sample = now.seconds_since(&call_started).max(0).unsigned_abs();
            elapsed_watermark = elapsed_watermark.max(sample);
            if elapsed_watermark >= MAX_CALL_DEADLINE_SECONDS {
                let detail = RetryStop::DeadlineExhausted.detail().to_string();
                let error = exhaustion_error(
                    rate_limited_kind,
                    &provider,
                    &operation,
                    call,
                    detail,
                    observed_reset_at,
                );
                return Err(refused(error, delivery));
            }
            let budget = MAX_CALL_DEADLINE.saturating_sub(Duration::from_secs(elapsed_watermark));
            self.check_rate_limit(&route, call, &now).map_err(|error| refused(error, delivery))?;
            if in_background_pass() {
                let reserved = self
                    .rate_limits
                    .reserve_reset_for(self.scope(), route.resource(), &now)
                    .map_err(|error| refused(error, delivery))?;
                if let Some(reset) = reserved {
                    let detail = BACKGROUND_RESERVE_ACTIVE.to_owned();
                    let error = rate_limited_refusal(
                        &provider,
                        RateLimitKind::BackgroundReserve,
                        &operation,
                        Some(call),
                        detail,
                        Some(reset),
                    );
                    return Err(refused(error, delivery));
                }
            }
            let request = self
                .signed_request(&method, &url, body.as_ref(), conditional)
                .await
                .map_err(|error| refused(error, delivery))?;
            let permit = self.github_permit().await.map_err(|error| refused(error, delivery))?;
            let sending_at = self.clock.now().map_err(|error| refused(error, delivery))?;
            self.check_rate_limit(&route, call, &sending_at)
                .map_err(|error| refused(error, delivery))?;
            let sent = self.transport.send(request).await;
            let response = match sent {
                Ok(response) => response,
                Err(fault) => {
                    drop(permit);
                    rate_limited_kind = None;
                    observed_reset_at = None;
                    let attempt_delivery = fault.delivery;
                    delivery = delivery.across(attempt_delivery);
                    let context = RetryContext {
                        method: &plan.classify,
                        failure: fault.failure,
                        delivery: attempt_delivery,
                        advice: RetryAdvice::Absent,
                        budget,
                    };
                    match schedule.wait_for_retry(context).await {
                        Err(error) => return Err(refused(error, delivery)),
                        Ok(RetryDecision::Retry { .. }) => continue,
                        Ok(RetryDecision::GiveUp { .. }) => {
                            return Err(refused_after(fault.error, delivery, fault.failure));
                        }
                    }
                }
            };
            let attempt_delivery = status_delivery(response.status);
            delivery = delivery.across(attempt_delivery);
            let Some(failure) = classify_conditional_response(
                response.status,
                &response.headers,
                &response.body,
                validator_sent,
                expectation,
            ) else {
                let post_commit_fault = self.observe_delivery(&route, &response, call).err();
                drop(permit);
                return Ok(Attempted { response, post_commit_fault, delivery });
            };
            let verdict = self
                .observe_delivery(&route, &response, call)
                .map_err(|error| refused(error, delivery))?;
            drop(permit);
            let rate_limited = failure == ConnectionFailure::RateLimited
                || matches!(verdict.status, RateLimitStatus::Limited { .. });
            rate_limited_kind = match verdict.status {
                RateLimitStatus::Limited { kind, .. } => Some(kind),
                RateLimitStatus::Available { .. } => (failure == ConnectionFailure::RateLimited)
                    .then(|| response_limit_kind(&response)),
            };
            observed_reset_at = if rate_limited {
                cool_off_reset(&response.headers, &now, &verdict.status)
                    .map_err(|error| refused(error, delivery))?
            } else {
                None
            };
            if !failure.retryable() {
                return Ok(Attempted::clean(response, delivery));
            }
            let advice = match verdict.status {
                RateLimitStatus::Limited { retry_in_seconds, clamped, .. } => {
                    RetryAdvice::Wait { seconds: retry_in_seconds, clamped }
                }
                RateLimitStatus::Available { .. }
                    if failure == ConnectionFailure::ServerUnavailable =>
                {
                    retry_advice(&response.headers, &now)
                        .map_err(|error| refused(error, delivery))?
                }
                RateLimitStatus::Available { .. } => RetryAdvice::Absent,
            };
            let context = RetryContext {
                method: &plan.classify,
                failure,
                delivery: attempt_delivery,
                advice,
                budget,
            };
            match schedule.wait_for_retry(context).await {
                Err(error) => return Err(refused(error, delivery)),
                Ok(RetryDecision::Retry { .. }) => continue,
                Ok(RetryDecision::GiveUp { reason: RetryStop::UnsafeToRepeat }) => {
                    return Ok(Attempted::clean(response, delivery));
                }
                Ok(RetryDecision::GiveUp { reason }) => {
                    let mut detail = if failure == ConnectionFailure::EmptyResponse {
                        format!("{}; {}", failure.detail(), reason.detail())
                    } else {
                        reason.detail().to_string()
                    };
                    append_header_faults(&mut detail, &verdict.header_faults);
                    let error = exhaustion_error(
                        rate_limited_kind,
                        &provider,
                        &operation,
                        call,
                        detail,
                        observed_reset_at,
                    );
                    return Err(if rate_limited_kind.is_some() {
                        refused(error, delivery)
                    } else {
                        refused_after(error, delivery, failure)
                    });
                }
            }
        }
    }

    pub(super) async fn github_permit(&self) -> Result<Option<tokio::sync::OwnedSemaphorePermit>> {
        if self.scope().instance().kind() != ProviderKind::GitHub {
            return Ok(None);
        }
        self.github_requests
            .clone()
            .acquire_owned()
            .await
            .map(Some)
            .map_err(|_| invalid(GITHUB_PERMIT_CLOSED))
    }

    pub(super) fn call(&self, graphql_operation: Option<&'static str>) -> SpendCall {
        let caller = match self.caller {
            SpendCaller::ManualRefresh if in_background_pass() => SpendCaller::GuiPoll,
            caller => caller,
        };
        SpendCall { graphql_operation, source: self.credential_source, caller }
    }

    pub(super) fn check_rate_limit(
        &self,
        route: &ApiRoute<'_>,
        call: SpendCall,
        now: &Timestamp,
    ) -> Result<()> {
        let verdict = self.rate_limits.verdict_for(self.scope(), route.resource(), now)?;
        if let RateLimitStatus::Limited { until, retry_in_seconds, kind, .. } = &verdict.status {
            let mut detail =
                format!("{RATE_LIMIT_COOLOFF_ACTIVE}; retry in {retry_in_seconds} seconds");
            append_header_faults(&mut detail, &verdict.header_faults);
            return Err(rate_limited_refusal(
                self.scope().instance().kind().label(),
                *kind,
                &route.endpoint_template(),
                Some(call),
                detail,
                Some(until.epoch_seconds()),
            ));
        }
        Ok(())
    }

    pub(super) fn observe_delivery(
        &self,
        route: &ApiRoute<'_>,
        response: &HttpResponse,
        call: SpendCall,
    ) -> Result<RateLimitVerdict> {
        let observed_at = self.clock.now()?;
        let resource = budgeted_resource(&response.headers, route.resource());
        let remaining = read_first_numeric_header(&response.headers, &RATE_LIMIT_REMAINING_HEADERS);
        let reset = read_first_numeric_header(&response.headers, &RATE_LIMIT_RESET_HEADERS);
        let retry_after = retry_advice(&response.headers, &observed_at);
        tracing::info!(
            endpoint = %route.endpoint_template(),
            route = route.label(),
            graphql_operation = ?call.graphql_operation,
            credential_scope = call.source.label(),
            caller = call.caller.label(),
            status = response.status.as_u16(),
            resource,
            remaining = ?remaining,
            reset = ?reset,
            retry_after = ?retry_after,
            graphql_cost = ?graphql_cost(call, &response.body),
            "provider_rate_limit_observation"
        );
        if is_body_secondary_rate_limit(response.status, &response.headers, &response.body) {
            return self.rate_limits.observe_secondary_limit_for(
                self.scope(),
                route.resource(),
                &response.headers,
                &observed_at,
            );
        }
        self.rate_limits.observe_for(
            self.scope(),
            route.resource(),
            response.status,
            &response.headers,
            &observed_at,
        )
    }

    pub(super) async fn signed_request(
        &self,
        method: &Method,
        url: &Url,
        body: Option<&Vec<u8>>,
        conditional: &HeaderMap,
    ) -> Result<Request> {
        let (name, value) = match &self.session {
            None => self.credential.authorize(url)?,
            Some(session) => {
                let token = session.access_token().await?;
                self.credential.authorize_with(url, &token)?
            }
        };
        let mut request = Request::new(method.clone(), url.clone());
        let headers = request.headers_mut();
        headers.insert(name, value);
        headers.insert(USER_AGENT, HeaderValue::from_static(USER_AGENT_VALUE));
        match self.scope().instance().kind() {
            ProviderKind::GitHub => {
                headers.insert(ACCEPT, HeaderValue::from_static(GITHUB_ACCEPT));
                headers.insert("x-github-api-version", HeaderValue::from_static(GITHUB_VERSION));
            }
            ProviderKind::GitLab | ProviderKind::Forgejo => {
                headers.insert(ACCEPT, HeaderValue::from_static(JSON_CONTENT_TYPE));
            }
        }
        headers.extend(conditional.clone());
        if let Some(body) = body {
            headers.insert(CONTENT_TYPE, HeaderValue::from_static(JSON_CONTENT_TYPE));
            *request.body_mut() = Some(body.clone().into());
        }
        Ok(request)
    }

    pub(super) fn check_status(&self, url: &Url, response: &HttpResponse) -> Result<()> {
        self.check_status_as(url, response, self.call(None))
    }

    pub(super) fn check_write_status(
        &self,
        url: &Url,
        response: &HttpResponse,
        call: SpendCall,
    ) -> Result<()> {
        if let Some(refusal) = self.sign_on_refusal(response) {
            return Err(refusal);
        }
        let provider = self.scope().instance().kind().label().to_owned();
        match classify_response(response.status, &response.headers, &response.body) {
            Some(ConnectionFailure::Authorization) => {
                Err(Error::ProviderPermissionDenied { provider })
            }
            Some(failure) if is_write_refusal_status(response.status) => {
                Err(Error::ProviderRefused {
                    provider,
                    status_code: response.status.as_u16(),
                    detail: match provider_message(&response.body) {
                        Some(message) => message,
                        None => failure.detail().to_owned(),
                    },
                })
            }
            _ => self.check_status_as(url, response, call),
        }
    }

    pub(super) fn check_status_as(
        &self,
        url: &Url,
        response: &HttpResponse,
        call: SpendCall,
    ) -> Result<()> {
        if let Some(refusal) = self.sign_on_refusal(response) {
            return Err(refusal);
        }
        match classify_response(response.status, &response.headers, &response.body) {
            Some(failure) => Err(self.failure_error(call, url, response, failure)),
            None => Ok(()),
        }
    }

    fn sign_on_refusal(&self, response: &HttpResponse) -> Option<Error> {
        if response.status != StatusCode::FORBIDDEN {
            return None;
        }
        let blocked =
            provider_message(&response.body).and_then(|message| self.app_block(message.as_str()));
        match blocked {
            Some(refusal) => Some(refusal),
            None => self.sign_on_demand(&response.headers),
        }
    }

    pub(super) fn graphql_app_block(&self, value: &Value) -> Option<Error> {
        let errors = value.get("errors").and_then(Value::as_array)?;
        errors
            .iter()
            .filter_map(|error| error.get("message").and_then(Value::as_str))
            .find_map(|message| self.app_block(message))
    }

    fn app_block(&self, message: &str) -> Option<Error> {
        let instance = self.scope().instance();
        (instance.kind() == ProviderKind::GitHub && message.contains(GITHUB_APP_BLOCK_MARKER)).then(
            || Error::ProviderResponse {
                provider: instance.kind().label().to_owned(),
                status_code: StatusCode::FORBIDDEN.as_u16(),
                detail: GITHUB_APP_BLOCKED.to_owned(),
            },
        )
    }

    pub(super) fn sign_on_demand(&self, headers: &HeaderMap) -> Option<Error> {
        let instance = self.scope().instance();
        if instance.kind() != ProviderKind::GitHub {
            return None;
        }
        let demand = headers
            .get(GITHUB_SSO_HEADER)
            .and_then(|value| value.to_str().ok())?
            .strip_prefix(GITHUB_SSO_REQUIRED)?;
        let url = demand
            .trim()
            .strip_prefix(GITHUB_SSO_ADDRESS)
            .and_then(|address| trusted_address(address, instance.web_origin().host()));
        Some(Error::ProviderSignOnRequired { provider: instance.kind().label().to_owned(), url })
    }

    pub(super) fn response_reset_at(&self, headers: &HeaderMap) -> Result<Option<i64>> {
        reset_at(headers, &self.clock.now()?)
    }

    pub(super) fn failure_error(
        &self,
        call: SpendCall,
        url: &Url,
        response: &HttpResponse,
        failure: ConnectionFailure,
    ) -> Error {
        let provider = self.scope().instance().kind();
        if failure != ConnectionFailure::RateLimited {
            let resource = match failure {
                ConnectionFailure::Moved => repository_noun(url),
                _ => resource_noun(url),
            };
            return Error::ProviderResponse {
                provider: provider.label().to_string(),
                status_code: response.status.as_u16(),
                detail: failure.detail_for(call.source, resource),
            };
        }
        let operation = match ApiRoute::parse(self.scope().instance(), url) {
            Ok(route) => route.endpoint_template(),
            Err(error) => return error,
        };
        match self.response_reset_at(&response.headers) {
            Ok(reset_at) => rate_limited_refusal(
                provider.label(),
                response_limit_kind(response),
                &operation,
                Some(call),
                failure.detail().to_string(),
                reset_at,
            ),
            Err(error) => error,
        }
    }
}

fn trusted_address(address: &str, connected_host: &str) -> Option<String> {
    let url = Url::parse(address).ok()?;
    let trusted = url.scheme() == SECURE_SCHEME
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.host_str().is_some_and(|host| host == GITHUB_HOST || host == connected_host);
    trusted.then(|| url.into())
}

pub(super) fn refused(error: Error, delivery: WriteDelivery) -> RefusedCall {
    RefusedCall { error, delivery, exhausted_on: None }
}

fn refused_after(error: Error, delivery: WriteDelivery, failure: ConnectionFailure) -> RefusedCall {
    RefusedCall { error, delivery, exhausted_on: Some(failure) }
}

pub(super) fn write_outcome_for<T>(refused: RefusedCall) -> Result<WriteOutcome<T>> {
    match refused.delivery {
        WriteDelivery::Unconfirmed => {
            Ok(WriteOutcome::Uncertain { detail: format!("{UNCERTAIN_WRITE}: {}", refused.error) })
        }
        WriteDelivery::NeverSent => Err(refused.error.with_dispatch_phase(DispatchPhase::PreSend)),
        WriteDelivery::Rejected | WriteDelivery::Answered => {
            Err(refused.error.with_dispatch_phase(DispatchPhase::PostSend))
        }
    }
}

pub(super) fn confirmed_outcome<T>(value: T, post_commit_fault: Option<Error>) -> WriteOutcome<T> {
    WriteOutcome::confirmed(value, post_commit_fault.map(|error| error.to_string()))
}

pub(super) fn read_post_commit_fault(provider: &str, fault: &Error) -> Error {
    Error::Provider {
        provider: provider.to_string(),
        detail: format!("{READ_POST_COMMIT_FAULT}: {fault}"),
    }
}

pub(super) fn uncertain_decode_detail(
    decode_error: &Error,
    post_commit_fault: Option<&Error>,
) -> String {
    let mut detail = format!("{UNCERTAIN_WRITE}: {decode_error}");
    if let Some(fault) = post_commit_fault {
        detail.push_str(POST_COMMIT_FAULT_PREFIX);
        detail.push_str(&fault.to_string());
    }
    detail
}

pub(super) fn provider_error(failure: ConnectionFailure) -> Error {
    if failure == ConnectionFailure::RateLimited {
        rate_limited_refusal(
            TRANSPORT_PROVIDER,
            RateLimitKind::Primary,
            TRANSPORT_OPERATION,
            None,
            failure.detail().to_string(),
            None,
        )
    } else {
        Error::Provider {
            provider: TRANSPORT_PROVIDER.to_string(),
            detail: failure.detail().to_string(),
        }
    }
}

fn oversized_detail(bytes_read: u64) -> String {
    format!("{OVERSIZED_RESPONSE}: cap={MAX_RESPONSE_BYTES} bytes, read={bytes_read} bytes")
}

pub(super) fn oversized_response(bytes_read: u64) -> TransportFault {
    let error = Error::ProviderResponseOversized { reason: oversized_detail(bytes_read) };
    TransportFault::with_error(ConnectionFailure::Protocol, error)
}

pub(super) fn decode_body(response: &HttpResponse, context: &str) -> Result<Value> {
    if response.body.len() > MAX_RESPONSE_BYTES {
        return Err(invalid(&format!(
            "{context}: {}; status={}",
            oversized_detail(response.body.len() as u64),
            response.status
        )));
    }
    serde_json::from_slice(&response.body).map_err(|error| {
        invalid(&format!(
            "{context}: {INVALID_JSON_RESPONSE}; status={}; category={}; line={}; column={}; body_bytes={}",
            response.status,
            json_error_category(&error),
            error.line(),
            error.column(),
            response.body.len()
        ))
    })
}

fn json_error_category(error: &serde_json::Error) -> &'static str {
    match error.classify() {
        serde_json::error::Category::Io => JSON_CATEGORY_IO,
        serde_json::error::Category::Syntax => JSON_CATEGORY_SYNTAX,
        serde_json::error::Category::Data => JSON_CATEGORY_DATA,
        serde_json::error::Category::Eof => JSON_CATEGORY_EOF,
    }
}

pub(super) fn transport_fault(error: &reqwest::Error, response_received: bool) -> TransportFault {
    let signature = ErrorSignature::from_transport_error(error);
    let failure = classify_transport(&signature);
    let delivery = signature.delivery(response_received);
    match blocked_local_host(error, failure, &signature) {
        Some((host, cause)) => {
            let error = Error::Transport { host, username: None, cause };
            TransportFault { failure, error, delivery }
        }
        None => TransportFault::with_delivery(failure, delivery),
    }
}

fn blocked_local_host(
    error: &reqwest::Error,
    failure: ConnectionFailure,
    signature: &ErrorSignature,
) -> Option<(String, shared_errors::TransportCause)> {
    use shared_errors::TransportCause;
    let cause = match failure {
        ConnectionFailure::Routing if !signature.chain.contains(REFUSED_MARKER) => {
            TransportCause::Unreachable
        }
        ConnectionFailure::Timeout => TransportCause::TimedOut,
        ConnectionFailure::Dns => TransportCause::Dns,
        _ => return None,
    };
    let host = error.url()?.host_str()?;
    shared_errors::local_network_may_block(host, cause).then(|| (host.to_owned(), cause))
}

pub(super) fn transport_error(error: &reqwest::Error) -> Error {
    provider_error(classify_transport(&ErrorSignature::from_transport_error(error)))
}

pub(super) fn log_absent(status: StatusCode) -> bool {
    status == StatusCode::GONE || endpoint_absent(status)
}

pub(super) fn endpoint_absent(status: StatusCode) -> bool {
    matches!(
        status,
        StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED | StatusCode::NOT_IMPLEMENTED
    )
}

pub(super) fn stack_absent(status: StatusCode) -> bool {
    endpoint_absent(status) || status == StatusCode::UNPROCESSABLE_ENTITY
}

pub(super) fn encode_request(payload: &impl serde::Serialize) -> Result<Vec<u8>> {
    let bytes = serde_json::to_vec(payload).map_err(|_| invalid(REQUEST_NOT_ENCODABLE))?;
    if bytes.len() > MAX_REQUEST_BYTES {
        return Err(invalid(REQUEST_TOO_LARGE));
    }
    Ok(bytes)
}

fn exhaustion_error(
    rate_limited: Option<RateLimitKind>,
    provider: &str,
    operation: &str,
    call: SpendCall,
    detail: String,
    reset_at: Option<i64>,
) -> Error {
    if let Some(kind) = rate_limited {
        rate_limited_refusal(provider, kind, operation, Some(call), detail, reset_at)
    } else {
        Error::Provider { provider: provider.to_owned(), detail }
    }
}

fn response_limit_kind(response: &HttpResponse) -> RateLimitKind {
    if is_secondary_rate_limit(response.status, &response.headers)
        || is_body_secondary_rate_limit(response.status, &response.headers, &response.body)
    {
        RateLimitKind::Secondary
    } else {
        RateLimitKind::Primary
    }
}

pub(super) fn rate_limited_refusal(
    provider: &str,
    kind: RateLimitKind,
    operation: &str,
    call: Option<SpendCall>,
    detail: String,
    reset_at: Option<i64>,
) -> Error {
    tracing::warn!(
        provider,
        operation,
        graphql_operation = ?call.and_then(|call| call.graphql_operation),
        credential_scope = call.map(|call| call.source.label()),
        caller = call.map(|call| call.caller.label()),
        category = GRAPHQL_ERROR_RATE_LIMITED,
        reset_at = ?reset_at,
        "provider_rate_limited"
    );
    Error::RateLimited { provider: provider.to_string(), kind, detail, reset_at }
}

fn cool_off_reset(
    headers: &HeaderMap,
    now: &Timestamp,
    status: &RateLimitStatus,
) -> Result<Option<i64>> {
    let from_headers = reset_at(headers, now)?;
    Ok(match status {
        RateLimitStatus::Limited { until, .. } => from_headers.or(Some(until.epoch_seconds())),
        RateLimitStatus::Available { .. } => from_headers,
    })
}

fn append_header_faults(detail: &mut String, faults: &[RateLimitHeaderFault]) {
    if faults.is_empty() {
        return;
    }
    detail.push_str(HEADER_DIAGNOSTICS_PREFIX);
    for (index, fault) in faults.iter().enumerate() {
        if index > 0 {
            detail.push_str(HEADER_DIAGNOSTICS_JOIN);
        }
        detail.push_str(fault.label());
    }
}
