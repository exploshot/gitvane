use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};

use regex::{Captures, Regex};
use reqwest::{Client, Response, Url, multipart, redirect::Policy};
use serde_json::{Value, json};
use shared_errors::{Error, Result};
use shared_types::{
    FeedbackAttachment, FeedbackAttachmentKind, FeedbackDraft, FeedbackKind, FeedbackReceipt,
    FeedbackReporter,
};
use tokio::sync::Semaphore;

pub const FEEDBACK_ORIGIN: &str = "https://aethercrystal.youtrack.cloud";
pub const FEEDBACK_FORM_UUID: &str = "fdd71457-992d-4f27-9644-85d2f2dd0766";
// see NGG-286
pub const FEEDBACK_ANONYMOUS_EMAIL: &str = "feedback@gitvane.dev";
pub const FEEDBACK_MAX_EMAIL_BYTES: usize = 254;
pub const FEEDBACK_MAX_SUMMARY_BYTES: usize = 255;
pub const FEEDBACK_MAX_DESCRIPTION_BYTES: usize = 32_768;
pub const FEEDBACK_MAX_ATTACHMENTS: usize = 5;
pub const FEEDBACK_MAX_FILE_BYTES: usize = 5 * 1024 * 1024;
pub const FEEDBACK_MAX_TOTAL_BYTES: usize = 15 * 1024 * 1024;
pub const FEEDBACK_MAX_LOG_BYTES: usize = 1024 * 1024;
const BASE64_BYTES_PER_BLOCK: usize = 3;
const BASE64_CHARS_PER_BLOCK: usize = 4;
pub const FEEDBACK_MAX_BASE64_CHARS: usize =
    FEEDBACK_MAX_FILE_BYTES.div_ceil(BASE64_BYTES_PER_BLOCK) * BASE64_CHARS_PER_BLOCK;
const MAX_UNIQUE_KIND_COUNT: usize = 1;
const REDACTED: &str = "[REDACTED]";
const LOG_REGEX: &str = "log redaction pattern is invalid";
const AUTH_HEADER_PATTERN: &str = r"(?im)\b((?:proxy-)?authorization\s*:\s*)[^\r\n]+";
const AUTH_PATTERN: &str = r"(?i)\b(?:bearer|basic)\s+[^\s,;]+";
const URL_PATTERN: &str = r#"(?i)\b([a-z][a-z0-9+.-]*://)[^\s/@:"]*:[^\s/@"]+@"#;
const KEY_BLOCK_PATTERN: &str = r"(?s)-----BEGIN [A-Z0-9 ]+-----.*?(?:-----END [A-Z0-9 ]+-----|\z)";
const OPAQUE_TOKEN_PATTERN: &str = "[A-Za-z0-9_+=-]{32,}";
const ABSOLUTE_PATH_PATTERN: &str = r#"(?m)(^|\\[nrt]|file://|[\s"'`(\[=:<>,|])/(?:Users|Volumes|etc|home|media|mnt|nix|opt|private|root|run|srv|tmp|var)(?:/[^\s"'`\\/:;,)\]<>|]+(?:\\{0,2} +[^\s"'`\\/:;,)\]<>|]+){0,4})*/([^\s"'`\\/:;,)\]<>|]+)"#;
const ABSOLUTE_PATH_REPLACEMENT: &str = "${1}<path>/${2}";
const EMAIL_PATTERN: &str = r"(?i)\b[A-Z0-9._%+-]+@[A-Z0-9.-]+\.[A-Z]{2,}\b";
const TOKEN_VALUE_PATTERN: &str =
    r"(?i)\b(?:gh[oprsu]_|github_pat_|glpat-|sk-|xapp-|xox[a-z]-)[A-Za-z0-9_./+=-]{8,}";
const JWT_PATTERN: &str = r"\b[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\b";
const CLOUD_KEY_PATTERN: &str = r"\b(?:A[KS]IA[0-9A-Z]{16}\b|AIza[0-9A-Za-z_-]{35})";
const KEY_PATTERN: &str = r#"(?i)"?\b[A-Za-z0-9_-]*(?:token|secret|password|passwd|api[_-]?key|private[_-]?key|credential|access[_-]?key)[A-Za-z0-9_-]*"?\s*[:=]\s*(?:"(?:\\.|[^"\\])*"|'[^']*'|[^\s,;}\]]+)"#;
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
const JPEG_SIGNATURE: &[u8] = b"\xff\xd8\xff";
const WEBP_RIFF: &[u8] = b"RIFF";
const WEBP_SIGNATURE: &[u8] = b"WEBP";
const WEBP_TAG_OFFSET: usize = 8;
const MAX_FILE_NAME_BYTES: usize = 255;
const PNG_TYPE: &str = "image/png";
const JPEG_TYPE: &str = "image/jpeg";
const WEBP_TYPE: &str = "image/webp";
const LOG_TYPE: &str = "text/plain";
const LOG_FILE_NAME: &str = "gitvane.log";
const VIEW_SCALE_INVALID: &str = "window scale factor";
const VIEW_WORKER_FAILED: &str = "encoding worker";
const VIEW_ENCODE_FAILED: &str = "png encoding";
const VIEW_FILE_NAME: &str = "gitvane-view.png";
const MAX_RESPONSE_BYTES: usize = 131_072;
const MAX_KIND_COUNT: usize = 64;
const TIMEOUT_SECONDS: u64 = 15;
const PROVIDER: &str = "YouTrack feedback";
const CONTRACT_CHANGED: &str =
    "The feedback form has changed or requires browser verification. Submission is unavailable.";
const CONNECTION_FAILED: &str =
    "Could not reach the feedback service. Check your connection and try again.";
const SUBMISSION_UNCERTAIN: &str = "Submission could not be confirmed. It may have reached YouTrack. Check your email before submitting again.";
const CONFIG_FIELDS: &str = "form(uuid,useCaptcha,disabled,allowedOrigins,blocks(id,$type,maxSize,maxFileSize,projectField(id,$type,canBeEmpty,field(name,fieldType(isMultiValue,isBundleType,valueType)))))";
const FIXTURE_ORIGIN_ENV: &str = "GITVANE_FEEDBACK_TEST_ORIGIN";
const LOOPBACK_HOST: &str = "127.0.0.1";
const LOOPBACK_SCHEME: &str = "http";
const ORIGIN_ROOT_PATH: &str = "/";
const INVALID_FIXTURE_ORIGIN: &str = "feedback test origin is invalid";
static SUBMISSION: Semaphore = Semaphore::const_new(1);

fn failure(detail: &str) -> Error {
    Error::Provider { provider: PROVIDER.into(), detail: detail.into() }
}

fn submission_uncertain() -> Error {
    Error::FeedbackDeliveryUncertain { detail: SUBMISSION_UNCERTAIN.into() }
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
    let error = || if uncertain { submission_uncertain() } else { failure(CONNECTION_FAILED) };
    if !response.status().is_success() {
        return Err(error());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| error())? {
        if bytes.len() + chunk.len() > MAX_RESPONSE_BYTES {
            return Err(error());
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| error())
}

pub fn valid_reporter_email(email: &str) -> bool {
    !email.is_empty()
        && email.len() <= FEEDBACK_MAX_EMAIL_BYTES
        && !email.chars().any(char::is_whitespace)
        && !email.chars().any(char::is_control)
        && email.split('@').count() == 2
        && !email.starts_with('@')
        && !email.ends_with('@')
}

pub fn redact_log(input: &str) -> Result<String> {
    let mut text = input.to_owned();
    for pattern in [
        KEY_BLOCK_PATTERN,
        AUTH_HEADER_PATTERN,
        AUTH_PATTERN,
        URL_PATTERN,
        KEY_PATTERN,
        TOKEN_VALUE_PATTERN,
        JWT_PATTERN,
        CLOUD_KEY_PATTERN,
    ] {
        let regex =
            Regex::new(pattern).map_err(|_| Error::FeedbackLogUnavailable { reason: LOG_REGEX })?;
        if pattern == AUTH_HEADER_PATTERN {
            text = regex.replace_all(&text, "${1}[REDACTED]").into_owned();
        } else if pattern == URL_PATTERN {
            text = regex.replace_all(&text, "${1}[REDACTED]@").into_owned();
        } else {
            text = regex.replace_all(&text, REDACTED).into_owned();
        }
    }
    let email = Regex::new(EMAIL_PATTERN)
        .map_err(|_| Error::FeedbackLogUnavailable { reason: LOG_REGEX })?;
    Ok(email.replace_all(&text, REDACTED).into_owned())
}

fn is_mixed_token(value: &str) -> bool {
    value.contains(|character: char| character.is_ascii_uppercase())
        && value.contains(|character: char| character.is_ascii_lowercase())
        && value.contains(|character: char| character.is_ascii_digit())
}

pub fn redact_for_remote(input: &str) -> Result<String> {
    let [opaque, paths] = [Regex::new(OPAQUE_TOKEN_PATTERN), Regex::new(ABSOLUTE_PATH_PATTERN)]
        .map(|regex| regex.map_err(|_| Error::FeedbackLogUnavailable { reason: LOG_REGEX }));
    let text = redact_log(input)?;
    let text = opaque?.replace_all(&text, |found: &Captures<'_>| {
        if is_mixed_token(&found[0]) { REDACTED.to_owned() } else { found[0].to_owned() }
    });
    Ok(paths?.replace_all(&text, ABSOLUTE_PATH_REPLACEMENT).into_owned())
}

fn detected_image_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(PNG_SIGNATURE) {
        Some(PNG_TYPE)
    } else if bytes.starts_with(JPEG_SIGNATURE) {
        Some(JPEG_TYPE)
    } else if bytes.starts_with(WEBP_RIFF)
        && bytes.get(WEBP_TAG_OFFSET..WEBP_TAG_OFFSET + WEBP_SIGNATURE.len())
            == Some(WEBP_SIGNATURE)
    {
        Some(WEBP_TYPE)
    } else {
        None
    }
}

fn valid_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_FILE_NAME_BYTES
        && name != "."
        && name != ".."
        && !name
            .chars()
            .any(|character| character.is_control() || character == '/' || character == '\\')
}

fn decode_attachment(attachment: &FeedbackAttachment) -> Result<Vec<u8>> {
    if !valid_file_name(&attachment.file_name) {
        return Err(Error::FeedbackAttachmentInvalid { reason: "file name" });
    }
    if attachment.data_base64.len() > FEEDBACK_MAX_BASE64_CHARS {
        return Err(Error::FeedbackAttachmentLimit { reason: "file size" });
    }
    let bytes = STANDARD
        .decode(&attachment.data_base64)
        .map_err(|_| Error::FeedbackAttachmentInvalid { reason: "base64 data" })?;
    // see NGG-1970
    if (bytes.is_empty() && attachment.kind != FeedbackAttachmentKind::Logs)
        || bytes.len() > FEEDBACK_MAX_FILE_BYTES
    {
        return Err(Error::FeedbackAttachmentLimit { reason: "file size" });
    }
    match attachment.kind {
        FeedbackAttachmentKind::ViewScreenshot | FeedbackAttachmentKind::UserImage => {
            let detected = detected_image_type(&bytes)
                .ok_or(Error::FeedbackAttachmentInvalid { reason: "image signature" })?;
            if attachment.content_type != detected
                || (attachment.kind == FeedbackAttachmentKind::ViewScreenshot
                    && detected != PNG_TYPE)
            {
                return Err(Error::FeedbackAttachmentInvalid { reason: "image content type" });
            }
        }
        FeedbackAttachmentKind::Logs => {
            if attachment.content_type != LOG_TYPE
                || attachment.file_name != LOG_FILE_NAME
                || bytes.len() > FEEDBACK_MAX_LOG_BYTES
                || std::str::from_utf8(&bytes).is_err()
            {
                return Err(Error::FeedbackAttachmentInvalid { reason: "log data" });
            }
            let text = std::str::from_utf8(&bytes)
                .map_err(|_| Error::FeedbackAttachmentInvalid { reason: "log data" })?;
            if redact_log(text)? != text {
                return Err(Error::FeedbackAttachmentInvalid { reason: "unredacted log data" });
            }
        }
    }
    Ok(bytes)
}

pub fn validate_attachments(attachments: &[FeedbackAttachment]) -> Result<Vec<Vec<u8>>> {
    if attachments.len() > FEEDBACK_MAX_ATTACHMENTS {
        return Err(Error::FeedbackAttachmentLimit { reason: "file count" });
    }
    let mut total = 0usize;
    let mut view_count = 0usize;
    let mut log_count = 0usize;
    let mut bytes = Vec::with_capacity(attachments.len());
    for attachment in attachments {
        let content = decode_attachment(attachment)?;
        total = total
            .checked_add(content.len())
            .ok_or(Error::FeedbackAttachmentLimit { reason: "total size" })?;
        if total > FEEDBACK_MAX_TOTAL_BYTES {
            return Err(Error::FeedbackAttachmentLimit { reason: "total size" });
        }
        view_count += usize::from(attachment.kind == FeedbackAttachmentKind::ViewScreenshot);
        log_count += usize::from(attachment.kind == FeedbackAttachmentKind::Logs);
        bytes.push(content);
    }
    if view_count > MAX_UNIQUE_KIND_COUNT || log_count > MAX_UNIQUE_KIND_COUNT {
        return Err(Error::FeedbackAttachmentLimit { reason: "duplicate attachment kind" });
    }
    Ok(bytes)
}

pub fn image_attachment(
    kind: FeedbackAttachmentKind,
    file_name: String,
    bytes: &[u8],
) -> Result<FeedbackAttachment> {
    if kind == FeedbackAttachmentKind::Logs {
        return Err(Error::FeedbackAttachmentInvalid { reason: "image kind" });
    }
    if bytes.len() > FEEDBACK_MAX_FILE_BYTES {
        return Err(Error::FeedbackAttachmentLimit { reason: "file size" });
    }
    let content_type = detected_image_type(bytes)
        .ok_or(Error::FeedbackAttachmentInvalid { reason: "image signature" })?;
    let attachment = FeedbackAttachment {
        kind,
        file_name,
        content_type: content_type.to_owned(),
        data_base64: STANDARD.encode(bytes),
    };
    decode_attachment(&attachment)?;
    Ok(attachment)
}

pub fn view_attachment(bytes: &[u8]) -> Result<FeedbackAttachment> {
    image_attachment(FeedbackAttachmentKind::ViewScreenshot, VIEW_FILE_NAME.to_owned(), bytes)
}

pub async fn view_attachment_from_rgba(
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    scale_factor: f32,
) -> Result<FeedbackAttachment> {
    tokio::task::spawn_blocking(move || encode_view_attachment(width, height, pixels, scale_factor))
        .await
        .map_err(|_| Error::FeedbackSnapshotFailed { reason: VIEW_WORKER_FAILED })?
}

fn encode_view_attachment(
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    scale_factor: f32,
) -> Result<FeedbackAttachment> {
    let capture = image::RgbaImage::from_raw(width, height, pixels)
        .ok_or(Error::FeedbackSnapshotFailed { reason: VIEW_ENCODE_FAILED })?;
    let logical = scaled_to_logical(capture, scale_factor)?;
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(logical.as_raw(), logical.width(), logical.height(), ExtendedColorType::Rgba8)
        .map_err(|_| Error::FeedbackSnapshotFailed { reason: VIEW_ENCODE_FAILED })?;
    view_attachment(&png)
}

fn scaled_to_logical(capture: image::RgbaImage, scale_factor: f32) -> Result<image::RgbaImage> {
    if !scale_factor.is_finite() || scale_factor < 1.0 {
        return Err(Error::FeedbackSnapshotFailed { reason: VIEW_SCALE_INVALID });
    }
    let logical_width = (capture.width() as f32 / scale_factor).round() as u32;
    let logical_height = (capture.height() as f32 / scale_factor).round() as u32;
    if logical_width == 0 || logical_height == 0 {
        return Err(Error::FeedbackSnapshotFailed { reason: VIEW_SCALE_INVALID });
    }
    Ok(image::imageops::resize(
        &capture,
        logical_width,
        logical_height,
        image::imageops::FilterType::Lanczos3,
    ))
}

pub fn log_attachment(text: &str) -> Result<FeedbackAttachment> {
    let attachment = FeedbackAttachment {
        kind: FeedbackAttachmentKind::Logs,
        file_name: LOG_FILE_NAME.to_owned(),
        content_type: LOG_TYPE.to_owned(),
        data_base64: STANDARD.encode(text.as_bytes()),
    };
    decode_attachment(&attachment)?;
    Ok(attachment)
}

pub fn submission_form(draft: &FeedbackDraft, payload: Value) -> Result<multipart::Form> {
    let contents = validate_attachments(&draft.attachments)?;
    let mut form = multipart::Form::new().text("feedbackForm", payload.to_string());
    for (attachment, bytes) in draft.attachments.iter().zip(contents) {
        let part = multipart::Part::bytes(bytes)
            .file_name(attachment.file_name.clone())
            .mime_str(&attachment.content_type)
            .map_err(|_| Error::FeedbackAttachmentInvalid { reason: "content type" })?;
        form = form.part("files", part);
    }
    Ok(form)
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
    validate_attachments(&draft.attachments)?;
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
    let mut attachments = 0;
    for block in blocks {
        match block["$type"].as_str() {
            Some("EmailFeedbackBlock") => email += 1,
            Some("SummaryFeedbackBlock") => summary += 1,
            Some("DescriptionFeedbackBlock") => description += 1,
            Some("AttachmentsFeedbackBlock") => attachments += 1,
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
    if email != 1 || summary != 1 || description != 1 || attachments != 1 {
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
        .multipart(submission_form(&draft, payload)?)
        .send()
        .await
        .map_err(|_| submission_uncertain())?;
    let receipt = read_json(response, true).await?;
    let id = receipt["idReadable"].as_str().ok_or_else(submission_uncertain)?;
    if !valid_id(id) {
        return Err(submission_uncertain());
    }
    Ok(FeedbackReceipt { issue_id: id.to_string() })
}
