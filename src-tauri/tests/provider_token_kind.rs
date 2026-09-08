use shared_types::provider::{ProviderConnectRequest, ProviderTokenKind};
use specta_typescript::{BigIntExportBehavior, Typescript};

#[test]
fn generated_provider_token_kinds_match_the_actual_ipc_and_stored_profile_wire_values() {
    let directory = tempfile::tempdir().unwrap();
    let output = directory.path().join("bindings.ts");
    ngg::specta_builder()
        .export(Typescript::default().bigint(BigIntExportBehavior::Number), &output)
        .unwrap();
    let bindings = std::fs::read_to_string(output).unwrap();
    let declarations: Vec<_> = bindings
        .lines()
        .filter(|line| line.starts_with("export type ProviderTokenKind = "))
        .collect();
    assert_eq!(declarations.len(), 1);
    let literals: Vec<_> = declarations[0]
        .split_once(" = ")
        .unwrap()
        .1
        .trim_end_matches(';')
        .split('|')
        .map(str::trim)
        .collect();
    assert_eq!(literals.len(), 2, "actual generated variant population");
    for kind in [ProviderTokenKind::PersonalAccess, ProviderTokenKind::OAuth] {
        let encoded = serde_json::to_string(&kind).unwrap();
        assert!(literals.contains(&encoded.as_str()), "missing wire value: {encoded}");
        assert_eq!(serde_json::from_str::<ProviderTokenKind>(&encoded).unwrap(), kind);
        let request = serde_json::json!({
            "kind": "gitHub", "deployment": "cloud",
            "apiOrigin": "https://api.github.com", "webOrigin": "https://github.com",
            "token": "fixture-token", "tokenKind": kind,
            "proxy": null, "trustedRootPem": null,
        });
        let decoded: ProviderConnectRequest = serde_json::from_value(request).unwrap();
        assert_eq!(decoded.token_kind, kind);
    }
}
