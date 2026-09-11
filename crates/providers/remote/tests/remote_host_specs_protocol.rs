use shared_types::remote_host_specs::{
    RemoteHostSpecs, RemoteHostSpecsRequest, REMOTE_HOST_SPECS_SCHEMA_VERSION,
};

const HOST: &str = "fixture.example.test";
const USER: &str = "fixture-user";
const PORT: u16 = 2222;
const CPU_COUNT: u32 = 8;
const TOTAL_MEMORY_BYTES: u64 = 34_359_738_368;
const OS_KERNEL: &str = "Linux 6.1.0 x86_64";

#[test]
fn a_request_round_trips_through_json_with_camel_case_field_names() {
    let request = RemoteHostSpecsRequest::new(HOST.to_owned(), Some(USER.to_owned()), PORT)
        .expect("valid remote host specs request");
    let encoded = serde_json::to_value(&request).expect("encode remote host specs request");
    assert_eq!(encoded["schemaVersion"], REMOTE_HOST_SPECS_SCHEMA_VERSION);
    assert_eq!(encoded["host"], HOST);
    assert_eq!(encoded["user"], USER);
    assert_eq!(encoded["port"], PORT);
    assert_eq!(encoded.as_object().expect("request object").len(), 4, "request field count");

    let decoded: RemoteHostSpecsRequest =
        serde_json::from_value(encoded).expect("decode remote host specs request");
    assert_eq!(decoded.host(), request.host());
    assert_eq!(decoded.user(), request.user());
    assert_eq!(decoded.port(), request.port());
}

#[test]
fn a_request_without_a_user_round_trips_with_a_null_field() {
    let request = RemoteHostSpecsRequest::new(HOST.to_owned(), None, PORT)
        .expect("valid remote host specs request without a user");
    let encoded = serde_json::to_value(&request).expect("encode remote host specs request");
    assert!(encoded["user"].is_null(), "an absent user encodes as null, not an absent key");

    let decoded: RemoteHostSpecsRequest =
        serde_json::from_value(encoded).expect("decode remote host specs request");
    assert_eq!(decoded.user(), None);
}

#[test]
fn a_wrong_schema_version_is_refused_on_decode() {
    let payload = serde_json::json!({
        "schemaVersion": REMOTE_HOST_SPECS_SCHEMA_VERSION + 1,
        "host": HOST,
        "user": USER,
        "port": PORT,
    });
    let outcome: Result<RemoteHostSpecsRequest, _> = serde_json::from_value(payload);
    assert!(outcome.is_err(), "a mismatched schema version must not decode");
}

#[test]
fn an_unknown_field_is_refused_on_decode() {
    let payload = serde_json::json!({
        "schemaVersion": REMOTE_HOST_SPECS_SCHEMA_VERSION,
        "host": HOST,
        "user": USER,
        "port": PORT,
        "path": "/etc/passwd",
    });
    let outcome: Result<RemoteHostSpecsRequest, _> = serde_json::from_value(payload);
    assert!(outcome.is_err(), "an unrecognised field must not decode silently");
}

#[test]
fn the_response_round_trips_through_json_with_camel_case_field_names() {
    let specs = RemoteHostSpecs::new(CPU_COUNT, TOTAL_MEMORY_BYTES, OS_KERNEL.to_owned())
        .expect("valid remote host specs response");
    let encoded = serde_json::to_value(&specs).expect("encode remote host specs response");
    assert_eq!(encoded["schemaVersion"], REMOTE_HOST_SPECS_SCHEMA_VERSION);
    assert_eq!(encoded["cpuCount"], CPU_COUNT);
    assert_eq!(encoded["totalMemoryBytes"], TOTAL_MEMORY_BYTES);
    assert_eq!(encoded["osKernel"], OS_KERNEL);
    assert_eq!(encoded.as_object().expect("response object").len(), 4, "response field count");

    let decoded: RemoteHostSpecs =
        serde_json::from_value(encoded).expect("decode remote host specs response");
    assert_eq!(decoded, specs);
}
