use gitvane_core::conflict_host::HostErrorClass;
use shared_errors::ErrorClass;

#[test]
fn unavailable_error_class_survives_host_wire_round_trip() {
    let host_class = HostErrorClass::from(ErrorClass::Unavailable);
    let wire = serde_json::to_string(&host_class).expect("serialize host class");
    assert_eq!(wire, "\"unavailable\"");
    let decoded: HostErrorClass = serde_json::from_str(&wire).expect("deserialize host class");
    assert!(matches!(&decoded, HostErrorClass::Unavailable));
    assert_eq!(ErrorClass::from(decoded), ErrorClass::Unavailable);
}
