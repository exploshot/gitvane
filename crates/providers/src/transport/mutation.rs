use graphql_client::{GraphQLQuery, Response};
use reqwest::{Method, header::HeaderMap};
use serde_json::Value;
use shared_errors::{DispatchPhase, Error, Result};

use super::backoff::BackoffPolicy;
use super::diagnostics::{BodyExpectation, WriteDelivery};
use super::graphql::{GRAPHQL_ERROR_FORBIDDEN, GRAPHQL_ERROR_NOT_FOUND};
use super::{
    ApiClient, AttemptPlan, GRAPHQL_ERROR_RATE_LIMITED, confirmed_outcome, encode_request,
    graphql_error_category, refusal_text, uncertain_decode_detail, validate_graphql_envelope,
    write_outcome_for,
};
use crate::contract::{
    dto::{UNCERTAIN_WRITE, WriteOutcome},
    identity::ProviderKind,
};
use crate::wire::invalid;

const ERROR_TYPE_UNPROCESSABLE: &str = "UNPROCESSABLE";
const NOT_FOUND_STATUS: u16 = 404;
const UNPROCESSABLE_STATUS: u16 = 422;
const MUTATION_NOT_GITHUB: &str = "GitHub review mutations require a GitHub account";
const MUTATION_NOT_FOUND: &str = "the provider could not find the mutation target";
const MUTATION_UNPROCESSABLE: &str = "the provider refused the mutation as unprocessable";
const MUTATION_RESULT_UNDECODABLE: &str = "the provider mutation response could not be decoded";
const MUTATION_RESULT_MISSING: &str = "the provider response carried no mutation result";
const MUTATION_RESULT_WITH_ERRORS: &str = "the provider answered with a result and with errors";

fn pre_send(error: Error) -> Error {
    error.with_dispatch_phase(DispatchPhase::PreSend)
}

fn post_send(error: Error) -> Error {
    error.with_dispatch_phase(DispatchPhase::PostSend)
}

fn has_result_and_errors(value: &Value) -> bool {
    let errored =
        value.get("errors").and_then(Value::as_array).is_some_and(|list| !list.is_empty());
    let answered = value
        .get("data")
        .and_then(Value::as_object)
        .is_some_and(|data| data.values().any(|result| !result.is_null()));
    errored && answered
}

fn typed_mutation_error(error: &Value, provider: &str) -> Option<Error> {
    match (graphql_error_category(error), error.get("type").and_then(Value::as_str)) {
        (GRAPHQL_ERROR_FORBIDDEN, _) => {
            Some(Error::ProviderPermissionDenied { provider: provider.to_owned() })
        }
        (GRAPHQL_ERROR_NOT_FOUND, _) => Some(Error::ProviderRefused {
            provider: provider.to_owned(),
            status_code: NOT_FOUND_STATUS,
            detail: MUTATION_NOT_FOUND.to_owned(),
        }),
        (_, Some(ERROR_TYPE_UNPROCESSABLE)) => Some(Error::ProviderRefused {
            provider: provider.to_owned(),
            status_code: UNPROCESSABLE_STATUS,
            detail: match refusal_text(error) {
                Some(message) => message,
                None => MUTATION_UNPROCESSABLE.to_owned(),
            },
        }),
        _ => None,
    }
}

impl ApiClient {
    // Mutations are POST; only NeverSent or Rejected deliveries
    // retry, an unconfirmed send is reported Uncertain.
    pub(crate) async fn execute_github_mutation<Q: GraphQLQuery>(
        &self,
        variables: Q::Variables,
    ) -> Result<WriteOutcome<Q::ResponseData>> {
        let body = Q::build_query(variables);
        let operation = body.operation_name;
        if self.scope().instance().kind() != ProviderKind::GitHub {
            return Err(pre_send(invalid(MUTATION_NOT_GITHUB)));
        }
        let url = self.github_graphql_url().map_err(pre_send)?;
        let bytes = encode_request(&body).map_err(pre_send)?;
        let attempted = match self
            .attempt_classified(
                Method::POST,
                AttemptPlan::new(Method::POST, BackoffPolicy::bounded(), Some(operation)),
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
        self.check_write_status(&url, &response, self.call(Some(operation))).map_err(post_send)?;
        let value = match self.decode_response(&response, &url, operation) {
            Ok(value) => value,
            Err(error) => {
                return Ok(WriteOutcome::Uncertain {
                    detail: uncertain_decode_detail(&error, attempted.post_commit_fault.as_ref()),
                });
            }
        };
        if has_result_and_errors(&value) {
            return Ok(WriteOutcome::Uncertain {
                detail: format!("{UNCERTAIN_WRITE}: {MUTATION_RESULT_WITH_ERRORS}"),
            });
        }
        if let Some(refusal) = self.mutation_refusal(&value, &response.headers, operation)? {
            return Err(post_send(refusal));
        }
        match serde_json::from_value::<Response<Q::ResponseData>>(value) {
            Ok(Response { data: Some(data), .. }) => {
                Ok(confirmed_outcome(data, attempted.post_commit_fault))
            }
            Ok(_) => Ok(WriteOutcome::Uncertain {
                detail: format!("{UNCERTAIN_WRITE}: {MUTATION_RESULT_MISSING}"),
            }),
            Err(_) => Ok(WriteOutcome::Uncertain {
                detail: format!("{UNCERTAIN_WRITE}: {MUTATION_RESULT_UNDECODABLE}"),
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
            if let Some(demand) = self.sign_on_demand(headers) {
                return Ok(Some(demand));
            }
            if let Some(blocked) = self.graphql_app_block(value) {
                return Ok(Some(blocked));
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
        Ok(validate_graphql_envelope(
            value,
            operation,
            self.call(Some(operation)),
            kind,
            &self.clock.now()?,
            || self.response_reset_at(headers),
        )
        .err())
    }
}
