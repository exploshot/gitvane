use shared_types::submodule::{SubmoduleCheckout, SubmoduleDirty, SubmoduleHead};
use specta_typescript::{BigIntExportBehavior, Typescript};

#[test]
fn generated_available_checkout_fields_match_actual_ipc_serialization() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("bindings.ts");
    ngg::specta_builder()
        .export(Typescript::default().bigint(BigIntExportBehavior::Number), &output)
        .unwrap();
    let bindings = std::fs::read_to_string(output).unwrap();
    let declaration =
        bindings.lines().find(|line| line.starts_with("export type SubmoduleCheckout = ")).unwrap();
    let checkout = SubmoduleCheckout::Available {
        workdir_path: "/fixture/parent/child".into(),
        head: SubmoduleHead::Unborn,
        dirty: SubmoduleDirty::Clean,
        matches_head_pin: None,
        matches_index_pin: Some(false),
    };
    let encoded = serde_json::to_value(&checkout).unwrap();
    let object = encoded.as_object().unwrap();
    assert_eq!(object.len(), 6);
    for field in ["workdirPath", "matchesHeadPin", "matchesIndexPin"] {
        assert!(object.contains_key(field), "missing actual IPC field: {field}");
        assert!(declaration.contains(&format!("{field}: ")), "missing generated field: {field}");
    }
    for field in ["workdir_path", "matches_head_pin", "matches_index_pin"] {
        assert!(!object.contains_key(field));
        assert!(!declaration.contains(field));
    }
    assert_eq!(serde_json::from_value::<SubmoduleCheckout>(encoded).unwrap(), checkout);
}
