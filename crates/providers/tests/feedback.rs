use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::StreamExt;
use providers::feedback::{
    FEEDBACK_ANONYMOUS_EMAIL, FEEDBACK_FORM_UUID, FEEDBACK_MAX_ATTACHMENTS,
    FEEDBACK_MAX_DESCRIPTION_BYTES, FEEDBACK_MAX_FILE_BYTES, FEEDBACK_MAX_TOTAL_BYTES, form_field,
    image_attachment, log_attachment, redact_log, submission_form, submission_payload,
    validate_attachments, validate_draft,
};
use serde_json::{Value, json};
use shared_errors::Error;
use shared_types::{
    FeedbackAttachment, FeedbackAttachmentKind, FeedbackDraft, FeedbackKind, FeedbackReporter,
};

const FORM_GET_URL: &str = "https://aethercrystal.youtrack.cloud/api/feedbackForms/fdd71457-992d-4f27-9644-85d2f2dd0766?fields=form(uuid,useCaptcha,disabled,allowedOrigins,blocks(id,$type,projectField(id,$type,canBeEmpty,field(name,fieldType(isMultiValue,isBundleType,valueType)))))";
const WIDGET_GET_URL: &str =
    "https://aethercrystal.youtrack.cloud/static/simplified/form/form-asset.1ab3d5ac.js";
const FORM_GET_RESPONSE: &str = r#"{"form":{"useCaptcha":false,"allowedOrigins":null,"blocks":[{"id":"261-1","$type":"EmailFeedbackBlock"},{"id":"376-1","$type":"SummaryFeedbackBlock"},{"id":"547-1","$type":"DescriptionFeedbackBlock"},{"projectField":{"canBeEmpty":false,"$type":"EnumProjectCustomField","field":{"$type":"CustomField","name":"Type","fieldType":{"isBundleType":true,"isMultiValue":false,"valueType":"enum","$type":"FieldType"}},"id":"180-27"},"id":"302-3","$type":"CustomFieldFeedbackBlock"},{"id":"362-0","$type":"AttachmentsFeedbackBlock"}],"disabled":false,"uuid":"fdd71457-992d-4f27-9644-85d2f2dd0766","$type":"FeedbackForm"},"$type":"ClientFeedbackForm"}"#;
const WIDGET_SUBMIT_PATH: &str = "api/feedbackForms/fdd71457-992d-4f27-9644-85d2f2dd0766/submit?fields=idReadable,project(id,isDemo)";
const WIDGET_JSON_FIELD: &str = "feedbackForm";
const WIDGET_FILE_FIELD: &str = "files";

fn form() -> Value {
    json!({"form":{"uuid":FEEDBACK_FORM_UUID,"useCaptcha":false,"disabled":false,"allowedOrigins":null,
        "blocks":[{"$type":"EmailFeedbackBlock"},{"$type":"SummaryFeedbackBlock"},{"$type":"DescriptionFeedbackBlock"},
        {"$type":"CustomFieldFeedbackBlock","id":"302-3","projectField":{"id":"180-27","$type":"EnumProjectCustomField",
        "field":{"name":"Type","fieldType":{"isMultiValue":false,"valueType":"enum"}}}},
        {"$type":"AttachmentsFeedbackBlock","id":"362-0"}]}})
}

fn draft() -> FeedbackDraft {
    FeedbackDraft {
        reporter: FeedbackReporter::Named { email: "qa@example.test".into() },
        summary: "A reproducible problem".into(),
        description: "Steps entered by the user".into(),
        kind_id: "157-44".into(),
        attachments: Vec::new(),
    }
}

fn anonymous_draft() -> FeedbackDraft {
    FeedbackDraft { reporter: FeedbackReporter::Anonymous, ..draft() }
}

#[test]
fn discovers_form_ids_and_sends_only_explicit_user_fields() {
    let (block, field) = form_field(&form()).unwrap();
    assert_eq!(block, "302-3");
    let kinds = vec![FeedbackKind { id: "157-44".into(), name: "Question".into() }];
    assert!(!kinds.is_empty());
    let payload = submission_payload(&draft(), &field, &kinds).unwrap();
    assert_eq!(
        payload,
        json!({"email":"qa@example.test","summary":"A reproducible problem","description":"Steps entered by the user",
        "articleViews":[],"fields":[{"$type":"SingleEnumIssueCustomField","id":"180-27","value":{"id":"157-44"}}]})
    );
}

#[test]
fn changed_form_contract_fails_visibly_before_submission() {
    let mut cases = vec![];
    for key in ["useCaptcha", "disabled"] {
        let mut changed = form();
        changed["form"][key] = json!(true);
        cases.push(changed);
    }
    let mut changed = form();
    changed["form"]["blocks"].as_array_mut().unwrap().push(json!({"$type":"UnknownRequiredBlock"}));
    cases.push(changed);
    let mut changed = form();
    changed["form"]["blocks"][3]["id"] = json!("../other-form");
    cases.push(changed);
    let mut changed = form();
    changed["form"]["allowedOrigins"] = json!(["https://other.test"]);
    cases.push(changed);
    assert!(cases.len() > 1);
    for case in cases {
        assert!(matches!(form_field(&case), Err(Error::Provider { .. })));
    }
}

#[test]
fn rejects_invalid_or_oversized_feedback_and_unknown_kind() {
    let mut invalid = draft();
    invalid.reporter = FeedbackReporter::Named { email: "invalid".into() };
    assert!(matches!(validate_draft(&invalid), Err(Error::Validation { .. })));
    invalid = draft();
    invalid.description = "x".repeat(FEEDBACK_MAX_DESCRIPTION_BYTES + 1);
    assert!(matches!(validate_draft(&invalid), Err(Error::Validation { .. })));
    assert!(matches!(submission_payload(&draft(), "180-27", &[]), Err(Error::Provider { .. })));
}

#[test]
fn rejects_duplicate_feedback_kind_ids() {
    let kinds = vec![
        FeedbackKind { id: "157-44".into(), name: "Question".into() },
        FeedbackKind { id: "157-44".into(), name: "Suggestion".into() },
    ];
    assert!(matches!(submission_payload(&draft(), "180-27", &kinds), Err(Error::Provider { .. })));
}

#[test]
fn anonymous_reporter_substitutes_the_gitvane_owned_address() {
    let kinds = vec![FeedbackKind { id: "157-44".into(), name: "Question".into() }];
    assert!(validate_draft(&anonymous_draft()).is_ok());
    let payload = submission_payload(&anonymous_draft(), "180-27", &kinds).unwrap();
    assert_eq!(payload["email"], json!(FEEDBACK_ANONYMOUS_EMAIL));
    assert_ne!(FEEDBACK_ANONYMOUS_EMAIL, "qa@example.test");
}

#[test]
fn named_reporter_email_passes_through_unchanged() {
    let kinds = vec![FeedbackKind { id: "157-44".into(), name: "Question".into() }];
    let payload = submission_payload(&draft(), "180-27", &kinds).unwrap();
    assert_eq!(payload["email"], json!("qa@example.test"));
}

fn attachment(
    kind: FeedbackAttachmentKind,
    bytes: &[u8],
    name: &str,
    mime: &str,
) -> FeedbackAttachment {
    FeedbackAttachment {
        kind,
        file_name: name.to_owned(),
        content_type: mime.to_owned(),
        data_base64: STANDARD.encode(bytes),
    }
}

#[test]
fn rejects_images_with_wrong_magic_bytes() {
    let cases = [
        attachment(FeedbackAttachmentKind::UserImage, b"not a png", "a.png", "image/png"),
        attachment(FeedbackAttachmentKind::UserImage, b"RIFFabcdFAIL", "a.webp", "image/webp"),
        attachment(FeedbackAttachmentKind::UserImage, b"GIF89a", "a.jpg", "image/jpeg"),
    ];
    assert_eq!(cases.len(), 3);
    for case in cases {
        assert!(matches!(
            validate_attachments(&[case]),
            Err(Error::FeedbackAttachmentInvalid { .. })
        ));
    }
}

#[test]
fn empty_log_preview_is_valid_but_empty_image_is_refused() {
    // see NGG-1970
    let log = log_attachment("").unwrap();
    let contents = validate_attachments(&[log]).unwrap();
    assert_eq!(contents.len(), 1);
    assert!(contents[0].is_empty());
    let image = attachment(FeedbackAttachmentKind::UserImage, b"", "empty.png", "image/png");
    assert!(matches!(validate_attachments(&[image]), Err(Error::FeedbackAttachmentLimit { .. })));
}

#[test]
fn attachment_count_file_size_and_total_size_are_capped() {
    let png = b"\x89PNG\r\n\x1a\n";
    let small = attachment(FeedbackAttachmentKind::UserImage, png, "a.png", "image/png");
    let count_cases = vec![small.clone(); FEEDBACK_MAX_ATTACHMENTS + 1];
    assert!(count_cases.len() > FEEDBACK_MAX_ATTACHMENTS);
    assert!(matches!(
        validate_attachments(&count_cases),
        Err(Error::FeedbackAttachmentLimit { .. })
    ));

    let mut too_large = png.to_vec();
    too_large.resize(FEEDBACK_MAX_FILE_BYTES + 1, 0);
    assert!(too_large.len() > FEEDBACK_MAX_FILE_BYTES);
    let file_case =
        attachment(FeedbackAttachmentKind::UserImage, &too_large, "large.png", "image/png");
    assert!(matches!(
        validate_attachments(&[file_case]),
        Err(Error::FeedbackAttachmentLimit { .. })
    ));

    let mut chunk = png.to_vec();
    chunk.resize(FEEDBACK_MAX_FILE_BYTES, 0);
    let total_cases: Vec<_> = (0..FEEDBACK_MAX_ATTACHMENTS)
        .map(|index| {
            attachment(
                FeedbackAttachmentKind::UserImage,
                &chunk,
                &format!("{index}.png"),
                "image/png",
            )
        })
        .collect();
    assert!(total_cases.len() > FEEDBACK_MAX_TOTAL_BYTES / FEEDBACK_MAX_FILE_BYTES);
    assert!(matches!(
        validate_attachments(&total_cases),
        Err(Error::FeedbackAttachmentLimit { .. })
    ));
}

#[test]
fn redaction_covers_credentials_and_preserves_paths() {
    let cases = [
        ("Authorization: token opaque-secret", "opaque-secret", "Authorization: [REDACTED]"),
        ("Authorization: bearer opaque-secret", "opaque-secret", "Authorization: [REDACTED]"),
        ("Authorization: basic opaque-secret", "opaque-secret", "Authorization: [REDACTED]"),
        (
            "Authorization: digest username=alice, realm=example",
            "username=alice",
            "Authorization: [REDACTED]",
        ),
        ("Authorization: opaque-secret", "opaque-secret", "Authorization: [REDACTED]"),
        (
            "Proxy-Authorization: token opaque-secret",
            "opaque-secret",
            "Proxy-Authorization: [REDACTED]",
        ),
        ("path=/tmp/x,email=qa@example.test", "qa@example.test", "path=/tmp/x,email=[REDACTED]"),
        ("/home/qa/team/repo", "qa@example.test", "/home/qa/team/repo"),
        ("/home/alice@example.test/repo", "alice@example.test", "/home/[REDACTED]/repo"),
    ];
    assert!(cases.len() >= 5);
    for (input, secret, expected) in cases {
        let output = redact_log(input).unwrap();
        assert!(!output.contains(secret), "{input}");
        assert_eq!(output, expected);
    }
}

#[test]
fn redaction_covers_secret_keys_and_token_shapes() {
    let cases = [
        ("access_token=firstsecret", "firstsecret"),
        ("REFRESH_TOKEN=secondsecret", "secondsecret"),
        ("\"client_secret\": \"thirdsecret\"", "thirdsecret"),
        ("api_key=fourthsecret", "fourthsecret"),
        ("password=fifthsecret", "fifthsecret"),
        ("\"private_key\": \"sixthsecret\"", "sixthsecret"),
        ("db_password=seventhsecret", "seventhsecret"),
        ("AWS_SECRET_ACCESS_KEY=eighthsecret", "eighthsecret"),
        ("\"oauthToken\": \"ninthsecret\"", "ninthsecret"),
        ("customCredential=tenthsecret", "tenthsecret"),
        ("ghp_abcdefghijklmnop", "ghp_abcdefghijklmnop"),
        ("gho_abcdefghijklmnop", "gho_abcdefghijklmnop"),
        ("github_pat_abcdefghijklmnop", "github_pat_abcdefghijklmnop"),
        ("glpat-abcdefghijklmnop", "glpat-abcdefghijklmnop"),
        ("sk-abcdefghijklmnop", "sk-abcdefghijklmnop"),
        ("xoxb-abcdefghijklmnop", "xoxb-abcdefghijklmnop"),
        ("abcdefgh.ijklmnop.qrstuvwx", "abcdefgh.ijklmnop.qrstuvwx"),
        ("AKIAABCDEFGHIJKLMNOP", "AKIAABCDEFGHIJKLMNOP"),
    ];
    assert!(cases.len() >= 8);
    for (input, secret) in cases {
        let redacted = redact_log(input).unwrap();
        assert!(!redacted.contains(secret), "{input}");
        assert_eq!(redact_log(&redacted).unwrap(), redacted);
    }
}

#[test]
fn live_get_form_response_matches_widget_attachment_block() {
    assert!(FORM_GET_URL.starts_with("https://aethercrystal.youtrack.cloud/api/feedbackForms/"));
    assert!(WIDGET_GET_URL.ends_with("/static/simplified/form/form-asset.1ab3d5ac.js"));
    let response: Value = serde_json::from_str(FORM_GET_RESPONSE).unwrap();
    assert_eq!(response["form"]["uuid"], FEEDBACK_FORM_UUID);
    assert_eq!(response["form"]["blocks"].as_array().unwrap().len(), 5);
    assert_eq!(response["form"]["blocks"][4]["$type"], "AttachmentsFeedbackBlock");
    assert_eq!(response["form"]["blocks"][4]["id"], "362-0");
    assert_eq!(form_field(&response).unwrap(), ("302-3".into(), "180-27".into()));
}

#[tokio::test]
async fn multipart_submission_matches_widget_field_shape() {
    assert!(WIDGET_SUBMIT_PATH.contains(FEEDBACK_FORM_UUID));
    assert!(WIDGET_SUBMIT_PATH.ends_with("?fields=idReadable,project(id,isDemo)"));
    let mut draft = draft();
    for name in ["capture.png", "second.png"] {
        draft.attachments.push(
            image_attachment(
                FeedbackAttachmentKind::UserImage,
                name.to_owned(),
                b"\x89PNG\r\n\x1a\npixels",
            )
            .unwrap(),
        );
    }
    assert_eq!(draft.attachments.len(), 2);
    let payload = submission_payload(
        &draft,
        "180-27",
        &[FeedbackKind { id: "157-44".into(), name: "Question".into() }],
    )
    .unwrap();
    let chunks = submission_form(&draft, payload).unwrap().into_stream().collect::<Vec<_>>().await;
    assert!(!chunks.is_empty());
    let body: Vec<u8> = chunks.into_iter().flat_map(|chunk| chunk.unwrap().to_vec()).collect();
    let text = String::from_utf8_lossy(&body);
    assert_eq!(text.matches(&format!("name=\"{WIDGET_JSON_FIELD}\"")).count(), 1);
    assert_eq!(text.matches(&format!("name=\"{WIDGET_FILE_FIELD}\"")).count(), 2);
    assert!(text.contains("filename=\"capture.png\""));
    assert!(text.contains("filename=\"second.png\""));
    assert!(text.contains("Content-Type: image/png"));
    assert!(text.contains("\"summary\":\"A reproducible problem\""));
}

#[test]
fn lost_submission_receipt_is_delivery_uncertain() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::time::{Duration, Instant};

    const TEST: &str = "feedback::lost_submission_receipt_is_delivery_uncertain";
    const ORIGIN: &str = "GITVANE_FEEDBACK_TEST_ORIGIN";
    if std::env::var_os(ORIGIN).is_some() {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let error = runtime.block_on(providers::feedback::submit_feedback(draft())).unwrap_err();
        assert!(matches!(error, Error::FeedbackDeliveryUncertain { .. }), "{error:?}");
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let replies = [
            ("GET", form().to_string()),
            ("GET", json!([{"id":"157-44","name":"Bug"}]).to_string()),
            ("POST", "{}".into()),
        ];
        let mut observed = Vec::new();
        for (method, body) in replies {
            let deadline = Instant::now() + Duration::from_secs(20);
            let stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "feedback request missing");
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(error) => panic!("feedback fixture failed: {error}"),
                }
            };
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut reader = BufReader::new(stream);
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            assert!(line.starts_with(method));
            observed.push(method);
            let mut length = 0;
            loop {
                line.clear();
                assert!(reader.read_line(&mut line).unwrap() > 0);
                if line == "\r\n" {
                    break;
                }
                if let Some((name, value)) = line.split_once(':')
                    && name.eq_ignore_ascii_case("content-length")
                {
                    length = value.trim().parse::<usize>().unwrap();
                }
            }
            reader.read_exact(&mut vec![0; length]).unwrap();
            write!(reader.get_mut(), "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
        assert_eq!(observed, ["GET", "GET", "POST"]);
    });
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", TEST, "--nocapture"])
        .env(ORIGIN, origin)
        .output()
        .unwrap();
    server.join().unwrap();
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
