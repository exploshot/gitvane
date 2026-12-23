use shared_types::*;

#[test]
fn tag_annotation_accepts_only_the_message_and_rejects_client_signatures() {
    let message = serde_json::json!({ "message": "Release 1.0" });
    assert!(serde_json::from_value::<TagAnnotation>(message.clone()).is_ok());
    let mut legacy = message.clone();
    legacy["tagger"] = serde_json::to_value(signature()).unwrap();
    assert!(serde_json::from_value::<TagAnnotation>(legacy).is_err());
    let client_fields = ["tagger", "timestamp", "offsetMinutes", "name", "email"];
    let results: Vec<_> = client_fields
        .into_iter()
        .map(|field| {
            let mut request = message.clone();
            request[field] = serde_json::json!("client supplied");
            (field, serde_json::from_value::<TagAnnotation>(request))
        })
        .collect();
    assert_eq!(results.len(), 5);
    for (field, result) in results {
        assert!(result.is_err(), "{field}");
    }
}

fn signature() -> Signature {
    Signature {
        name: "Author".into(),
        email: "author@example.test".into(),
        timestamp: 1,
        offset_minutes: 60,
    }
}

#[test]
fn push_refspec_request_without_no_verify_defaults_to_false() {
    let request: PushRefspecRequest = serde_json::from_str(
        r#"{"remoteName":"origin","sourceBranch":"topic","destinationBranch":"main","expectedRemoteOid":null}"#,
    )
    .unwrap();
    assert!(!request.no_verify);
}
