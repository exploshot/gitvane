use base64::{Engine, engine::general_purpose::STANDARD};
use providers::feedback::{
    FEEDBACK_ANONYMOUS_EMAIL, FEEDBACK_FORM_UUID, FEEDBACK_MAX_ATTACHMENTS,
    FEEDBACK_MAX_FILE_BYTES, FEEDBACK_MAX_TOTAL_BYTES, form_field, redact_log, submission_payload,
    validate_attachments, validate_draft,
};
use serde_json::{Value, json};
use shared_errors::Error;
use shared_types::{
    FeedbackAttachment, FeedbackAttachmentKind, FeedbackDraft, FeedbackKind, FeedbackReporter,
};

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
fn anonymous_reporter_substitutes_the_gitvane_owned_address() {
    let kinds = vec![FeedbackKind { id: "157-44".into(), name: "Question".into() }];
    assert!(validate_draft(&anonymous_draft()).is_ok());
    let payload = submission_payload(&anonymous_draft(), "180-27", &kinds).unwrap();
    assert_eq!(payload["email"], json!(FEEDBACK_ANONYMOUS_EMAIL));
    assert_ne!(FEEDBACK_ANONYMOUS_EMAIL, "qa@example.test");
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
        ("DATABASE_URL=postgres://app:eleventhsecret@db/app", "eleventhsecret"),
        ("-----BEGIN PRIVATE KEY-----\ntwelfthsecret\n-----END PRIVATE KEY-----", "twelfthsecret"),
        ("-----BEGIN RSA PRIVATE KEY-----\nthirteenthsecret", "thirteenthsecret"),
    ];
    assert!(cases.len() >= 8);
    for (input, secret) in cases {
        let redacted = redact_log(input).unwrap();
        assert!(!redacted.contains(secret), "{input}");
        assert_eq!(redact_log(&redacted).unwrap(), redacted);
    }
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
