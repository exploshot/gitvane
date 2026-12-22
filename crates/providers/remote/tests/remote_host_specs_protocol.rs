use shared_types::remote_host_specs::{
    REMOTE_HOST_SPECS_SCHEMA_VERSION, RemoteHostSpecs, RemoteHostSpecsRequest,
};

const HOST: &str = "fixture.example.test";
const USER: &str = "fixture-user";
const PORT: u16 = 2222;
const CPU_COUNT: u32 = 8;
const TOTAL_MEMORY_BYTES: u64 = 34_359_738_368;
const OS_KERNEL: &str = "Linux 6.1.0 x86_64";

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
