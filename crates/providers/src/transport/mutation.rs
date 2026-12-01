use reqwest::{Method, header::HeaderMap};
use serde_json::Value;
use shared_errors::{DispatchPhase, Error, Result};

use super::diagnostics::{BodyExpectation, WriteDelivery};
use super::{
    ApiClient, GRAPHQL_ERROR_RATE_LIMITED, MAX_REQUEST_BYTES, confirmed_outcome,
    graphql_error_category, uncertain_decode_detail, validate_graphql_envelope, write_outcome_for,
};
use crate::contract::{
    dto::{UNCERTAIN_WRITE, WriteOutcome},
    identity::ProviderKind,
};
use crate::github_mutations::GitHubMutation;
use crate::wire::invalid;

const GRAPHQL_SEGMENT: &str = "graphql";
const ERROR_TYPE_FORBIDDEN: &str = "FORBIDDEN";
const ERROR_TYPE_NOT_FOUND: &str = "NOT_FOUND";
const ERROR_TYPE_UNPROCESSABLE: &str = "UNPROCESSABLE";
const NOT_FOUND_STATUS: u16 = 404;
const UNPROCESSABLE_STATUS: u16 = 422;
const MUTATION_NOT_GITHUB: &str = "GitHub review mutations require a GitHub account";
const MUTATION_NOT_ENCODABLE: &str = "provider mutation could not be encoded";
const MUTATION_TOO_LARGE: &str = "provider mutation exceeds its size limit";
const MUTATION_NOT_FOUND: &str = "the provider could not find the mutation target";
const MUTATION_UNPROCESSABLE: &str = "the provider refused the mutation as unprocessable";
const MUTATION_ERRORS_UNCATEGORISED: &str =
    "the provider reported GraphQL errors the mutation could not categorise";
const MUTATION_RESULT_MISSING: &str = "the provider response carried no mutation result";

fn pre_send(error: Error) -> Error {
    error.with_dispatch_phase(DispatchPhase::PreSend)
}

fn post_send(error: Error) -> Error {
    error.with_dispatch_phase(DispatchPhase::PostSend)
}

fn typed_mutation_error(error: &Value, provider: &str) -> Option<Error> {
    match error.get("type").and_then(Value::as_str) {
        Some(ERROR_TYPE_FORBIDDEN) => {
            Some(Error::ProviderPermissionDenied { provider: provider.to_owned() })
        }
        Some(ERROR_TYPE_NOT_FOUND) => Some(Error::ProviderResponse {
            provider: provider.to_owned(),
            status_code: NOT_FOUND_STATUS,
            detail: MUTATION_NOT_FOUND.to_owned(),
        }),
        Some(ERROR_TYPE_UNPROCESSABLE) => Some(Error::ProviderRefused {
            provider: provider.to_owned(),
            status_code: UNPROCESSABLE_STATUS,
            detail: MUTATION_UNPROCESSABLE.to_owned(),
        }),
        _ => None,
    }
}

impl ApiClient {
    // see NGG-3416: mutations are POST, classified POST so they never retry.
    pub(crate) async fn execute_github_mutation(
        &self,
        mutation: &GitHubMutation,
    ) -> Result<WriteOutcome<Value>> {
        if self.scope().instance().kind() != ProviderKind::GitHub {
            return Err(pre_send(invalid(MUTATION_NOT_GITHUB)));
        }
        let url = self.credential.origin().resolve(&[GRAPHQL_SEGMENT], &[]).map_err(pre_send)?;
        let bytes = serde_json::to_vec(&mutation.payload())
            .map_err(|_| pre_send(invalid(MUTATION_NOT_ENCODABLE)))?;
        if bytes.len() > MAX_REQUEST_BYTES {
            return Err(pre_send(invalid(MUTATION_TOO_LARGE)));
        }
        let attempted = match self
            .attempt_classified(
                Method::POST,
                Method::POST,
                url.clone(),
                Some(bytes),
                &HeaderMap::new(),
                BodyExpectation::Json,
            )
            .await
        {
            Ok(attempted) => attempted,
            Err(refused) => return write_outcome_for(refused),
        };
        let response = attempted.response;
        if !response.status.is_success() && attempted.delivery == WriteDelivery::Unconfirmed {
            return Ok(WriteOutcome::uncertain());
        }
        self.check_status(&url, &response).map_err(post_send)?;
        let value = match self.decode_response(&response, &url, mutation.operation()) {
            Ok(value) => value,
            Err(error) => {
                return Ok(WriteOutcome::Uncertain {
                    detail: uncertain_decode_detail(&error, attempted.post_commit_fault.as_ref()),
                });
            }
        };
        if let Some(refusal) =
            self.mutation_refusal(&value, &response.headers, mutation.operation())?
        {
            return Err(post_send(refusal));
        }
        match value.get("data").and_then(|data| data.get(mutation.result_field())) {
            Some(result) if result.is_object() => {
                Ok(confirmed_outcome(result.clone(), attempted.post_commit_fault))
            }
            _ => Ok(WriteOutcome::Uncertain {
                detail: format!("{UNCERTAIN_WRITE}: {MUTATION_RESULT_MISSING}"),
            }),
        }
    }

    fn mutation_refusal(
        &self,
        value: &Value,
        headers: &HeaderMap,
        operation: &'static str,
    ) -> Result<Option<Error>> {
        let Some(errors) = value.get("errors") else {
            return Ok(None);
        };
        let kind = self.scope().instance().kind();
        if let Some(listed) = errors.as_array() {
            if listed.is_empty() {
                return Ok(None);
            }
            let rate_limited = listed
                .iter()
                .any(|error| graphql_error_category(error) == GRAPHQL_ERROR_RATE_LIMITED);
            if !rate_limited
                && let Some(typed) =
                    listed.iter().find_map(|error| typed_mutation_error(error, kind.label()))
            {
                return Ok(Some(typed));
            }
        }
        let refusal =
            match validate_graphql_envelope(value, operation, kind, &self.clock.now()?, || {
                self.response_reset_at(headers)
            }) {
                Err(error) => error,
                Ok(()) => invalid(MUTATION_ERRORS_UNCATEGORISED),
            };
        Ok(Some(refusal))
    }
}
