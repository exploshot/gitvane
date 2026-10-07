use std::time::Duration;

use reqwest::{Client, Response, Url, multipart, redirect::Policy};
use serde_json::{Value, json};
use shared_errors::{Error, Result};
use shared_types::{FeedbackDraft, FeedbackKind, FeedbackReceipt, FeedbackReporter};
use tokio::sync::Semaphore;

pub const FEEDBACK_ORIGIN: &str = "https://aethercrystal.youtrack.cloud";
pub const FEEDBACK_FORM_UUID: &str = "fdd71457-992d-4f27-9644-85d2f2dd0766";
// see NGG-286
pub const FEEDBACK_ANONYMOUS_EMAIL: &str = "feedback@gitvane.dev";
pub const FEEDBACK_MAX_EMAIL_BYTES: usize = 254;
pub const FEEDBACK_MAX_SUMMARY_BYTES: usize = 255;
pub const FEEDBACK_MAX_DESCRIPTION_BYTES: usize = 32_768;
const MAX_RESPONSE_BYTES: usize = 131_072;
const MAX_KIND_COUNT: usize = 64;
const TIMEOUT_SECONDS: u64 = 15;
const PROVIDER: &str = "YouTrack feedback";
const CONTRACT_CHANGED: &str =
    "The feedback form has changed or requires browser verification. Submission is unavailable.";
const CONNECTION_FAILED: &str =
    "Could not reach the feedback service. Check your connection and try again.";
const SUBMISSION_UNCERTAIN: &str = "Submission could not be confirmed. It may have reached YouTrack. Check your email before submitting again.";
const CONFIG_FIELDS: &str = "form(uuid,useCaptcha,disabled,allowedOrigins,blocks(id,$type,projectField(id,$type,canBeEmpty,field(name,fieldType(isMultiValue,isBundleType,valueType)))))";
const FIXTURE_ORIGIN_ENV: &str = "GITVANE_FEEDBACK_TEST_ORIGIN";
const LOOPBACK_HOST: &str = "127.0.0.1";
const LOOPBACK_SCHEME: &str = "http";
const ORIGIN_ROOT_PATH: &str = "/";
const INVALID_FIXTURE_ORIGIN: &str = "feedback test origin is invalid";
static SUBMISSION: Semaphore = Semaphore::const_new(1);

fn failure(detail: &str) -> Error {
    Error::Provider { provider: PROVIDER.into(), detail: detail.into() }
}

fn endpoint() -> Result<String> {
    let origin = match std::env::var(FIXTURE_ORIGIN_ENV) {
        Ok(raw) => {
            let url = Url::parse(&raw)
                .map_err(|_| Error::Validation { reason: INVALID_FIXTURE_ORIGIN.to_owned() })?;
            if url.scheme() != LOOPBACK_SCHEME
                || url.host_str() != Some(LOOPBACK_HOST)
                || !url.username().is_empty()
                || url.password().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
                || url.path() != ORIGIN_ROOT_PATH
            {
                return Err(Error::Validation { reason: INVALID_FIXTURE_ORIGIN.to_owned() });
            }
            raw
        }
        Err(std::env::VarError::NotPresent) => FEEDBACK_ORIGIN.to_owned(),
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err(Error::Validation { reason: INVALID_FIXTURE_ORIGIN.to_owned() });
        }
    };
    Ok(format!("{}/api/feedbackForms/{FEEDBACK_FORM_UUID}", origin.trim_end_matches('/')))
}

fn client() -> Result<Client> {
    let mut builder =
        Client::builder().redirect(Policy::none()).timeout(Duration::from_secs(TIMEOUT_SECONDS));
    if std::env::var_os(FIXTURE_ORIGIN_ENV).is_some() {
        builder = builder.no_proxy();
    }
    builder.build().map_err(|_| failure(CONNECTION_FAILED))
}

async fn read_json(mut response: Response, uncertain: bool) -> Result<Value> {
    let detail = if uncertain { SUBMISSION_UNCERTAIN } else { CONNECTION_FAILED };
    if !response.status().is_success() {
        return Err(failure(detail));
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| failure(detail))? {
        if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
            return Err(failure(detail));
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| failure(detail))
}

fn valid_reporter_email(email: &str) -> bool {
    !email.is_empty()
        && email.len() <= FEEDBACK_MAX_EMAIL_BYTES
        && !email.chars().any(char::is_whitespace)
        && !email.chars().any(char::is_control)
        && email.split('@').count() == 2
        && !email.starts_with('@')
        && !email.ends_with('@')
}

pub fn validate_draft(draft: &FeedbackDraft) -> Result<()> {
    let reporter_valid = match &draft.reporter {
        FeedbackReporter::Anonymous => true,
        FeedbackReporter::Named { email } => valid_reporter_email(email),
    };
    if !reporter_valid
        || draft.summary.trim().is_empty()
        || draft.summary.len() > FEEDBACK_MAX_SUMMARY_BYTES
        || draft.summary.chars().any(char::is_control)
        || draft.description.len() > FEEDBACK_MAX_DESCRIPTION_BYTES
        || draft.kind_id.is_empty()
        || draft.kind_id.len() > FEEDBACK_MAX_SUMMARY_BYTES
    {
        return Err(Error::Validation {
            reason: "Provide a valid email, summary and feedback type within the form limits."
                .into(),
        });
    }
    Ok(())
}

pub fn form_field(config: &Value) -> Result<(String, String)> {
    let form = &config["form"];
    if form["uuid"].as_str() != Some(FEEDBACK_FORM_UUID)
        || form["disabled"].as_bool() != Some(false)
        || form["useCaptcha"].as_bool() != Some(false)
        || !form["allowedOrigins"].is_null()
    {
        return Err(failure(CONTRACT_CHANGED));
    }
    let blocks = form["blocks"].as_array().ok_or_else(|| failure(CONTRACT_CHANGED))?;
    let mut email = 0;
    let mut summary = 0;
    let mut description = 0;
    let mut field = None;
    for block in blocks {
        match block["$type"].as_str() {
            Some("EmailFeedbackBlock") => email += 1,
            Some("SummaryFeedbackBlock") => summary += 1,
            Some("DescriptionFeedbackBlock") => description += 1,
            Some("CustomFieldFeedbackBlock") => {
                let project_field = &block["projectField"];
                if field.is_some()
                    || project_field["$type"].as_str() != Some("EnumProjectCustomField")
                    || project_field["field"]["name"].as_str() != Some("Type")
                    || project_field["field"]["fieldType"]["isMultiValue"].as_bool() != Some(false)
                    || project_field["field"]["fieldType"]["valueType"].as_str() != Some("enum")
                {
                    return Err(failure(CONTRACT_CHANGED));
                }
                let block_id = block["id"].as_str().ok_or_else(|| failure(CONTRACT_CHANGED))?;
                let field_id =
                    project_field["id"].as_str().ok_or_else(|| failure(CONTRACT_CHANGED))?;
                if !valid_id(block_id) || !valid_id(field_id) {
                    return Err(failure(CONTRACT_CHANGED));
                }
                field = Some((block_id.to_string(), field_id.to_string()));
            }
            _ => return Err(failure(CONTRACT_CHANGED)),
        }
    }
    if email != 1 || summary != 1 || description != 1 {
        return Err(failure(CONTRACT_CHANGED));
    }
    field.ok_or_else(|| failure(CONTRACT_CHANGED))
}

fn valid_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= FEEDBACK_MAX_SUMMARY_BYTES
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn validate_kinds(kinds: &[FeedbackKind]) -> Result<()> {
    let mut ids = std::collections::HashSet::with_capacity(kinds.len());
    if kinds.is_empty()
        || kinds.len() > MAX_KIND_COUNT
        || kinds.iter().any(|kind| {
            !valid_id(&kind.id)
                || !ids.insert(kind.id.as_str())
                || kind.name.is_empty()
                || kind.name.len() > FEEDBACK_MAX_SUMMARY_BYTES
                || kind.name.chars().any(char::is_control)
        })
    {
        return Err(failure(CONTRACT_CHANGED));
    }
    Ok(())
}

async fn configuration(client: &Client) -> Result<(String, Vec<FeedbackKind>)> {
    let response = client
        .get(endpoint()?)
        .query(&[("fields", CONFIG_FIELDS)])
        .send()
        .await
        .map_err(|_| failure(CONNECTION_FAILED))?;
    let config = read_json(response, false).await?;
    let (block_id, field_id) = form_field(&config)?;
    let response = client
        .get(format!("{}/form/blocks/{block_id}/possibleValues", endpoint()?))
        .query(&[("fields", "id,name"), ("$top", "65")])
        .send()
        .await
        .map_err(|_| failure(CONNECTION_FAILED))?;
    let values = read_json(response, false).await?;
    let kinds: Vec<FeedbackKind> =
        serde_json::from_value(values).map_err(|_| failure(CONTRACT_CHANGED))?;
    validate_kinds(&kinds)?;
    Ok((field_id, kinds))
}

pub async fn feedback_kinds() -> Result<Vec<FeedbackKind>> {
    let (_, kinds) = configuration(&client()?).await?;
    Ok(kinds)
}

pub fn submission_payload(
    draft: &FeedbackDraft,
    field_id: &str,
    kinds: &[FeedbackKind],
) -> Result<Value> {
    validate_draft(draft)?;
    validate_kinds(kinds)?;
    if !valid_id(field_id) || !kinds.iter().any(|kind| kind.id == draft.kind_id) {
        return Err(failure(CONTRACT_CHANGED));
    }
    let email = match &draft.reporter {
        FeedbackReporter::Anonymous => FEEDBACK_ANONYMOUS_EMAIL,
        FeedbackReporter::Named { email } => email.as_str(),
    };
    Ok(json!({"email":email,"summary":draft.summary,"description":draft.description,
        "articleViews":[],"fields":[{"$type":"SingleEnumIssueCustomField","id":field_id,"value":{"id":draft.kind_id}}]}))
}

pub async fn submit_feedback(draft: FeedbackDraft) -> Result<FeedbackReceipt> {
    validate_draft(&draft)?;
    let _permit = SUBMISSION
        .try_acquire()
        .map_err(|_| failure("A feedback submission is already in progress."))?;
    let client = client()?;
    let (field_id, kinds) = configuration(&client).await?;
    let payload = submission_payload(&draft, &field_id, &kinds)?;
    let response = client
        .post(format!("{}/submit", endpoint()?))
        .query(&[("fields", "idReadable")])
        .multipart(multipart::Form::new().text("feedbackForm", payload.to_string()))
        .send()
        .await
        .map_err(|_| failure(SUBMISSION_UNCERTAIN))?;
    let receipt = read_json(response, true).await?;
    let id = receipt["idReadable"].as_str().ok_or_else(|| failure(SUBMISSION_UNCERTAIN))?;
    if !valid_id(id) {
        return Err(failure(SUBMISSION_UNCERTAIN));
    }
    Ok(FeedbackReceipt { issue_id: id.to_string() })
}
