const EXPECTED_COMMAND_COUNT: usize = 250;
const COMMAND_SIGNATURE_PREFIX: &str = "async ";

#[test]
fn registered_command_signatures_match_the_specta_export() {
    let expected: Vec<&str> = include_str!("fixtures/ipc_command_signatures.txt").lines().collect();
    assert_eq!(expected.len(), EXPECTED_COMMAND_COUNT);

    let exported = ngg::specta_builder()
        .export_str(ngg::specta_typescript_config())
        .expect("registered command export");
    let actual: Vec<&str> =
        exported.lines().filter(|line| line.starts_with(COMMAND_SIGNATURE_PREFIX)).collect();
    assert_eq!(actual.len(), EXPECTED_COMMAND_COUNT);

    for (index, (expected, actual)) in expected.iter().zip(&actual).enumerate() {
        assert_eq!(actual, expected, "registered command signature {index}");
    }
}
