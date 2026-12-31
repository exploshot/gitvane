use gitvane_core::fit_suggestions::check_fit_suggestions;

fn read(path: &str) -> Option<String> {
    match path {
        "app.rs" => Some("use it;\nconst VERSION: u32 = 3;\n".to_owned()),
        "server.ts" => Some("export const version = 3;\n".to_owned()),
        _ => None,
    }
}

fn item(path: &str, line: u32, text: &str) -> String {
    format!(
        "{{\"from\":{{\"path\":\"app.rs\",\"line\":2,\"text\":\"VERSION: u32 = 3\"}},\
         \"to\":{{\"path\":\"{path}\",\"line\":{line},\"text\":\"{text}\"}},\
         \"agreement\":\"protocol version\"}}"
    )
}

#[test]
fn a_suggestion_with_a_wrong_place_or_text_is_dropped_and_counted() {
    let answer = format!(
        "Found:\n[{},{},{},{},{}]",
        item("server.ts", 1, "version = 3"),
        item("server.ts", 1, "version = 4"),
        item("server.ts", 2, "version = 3"),
        item("missing.ts", 1, "version = 3"),
        item("server.ts", 0, "version = 3"),
    );
    let checked = check_fit_suggestions(&answer, read).expect("a list");
    assert_eq!(checked.kept.len(), 1);
    assert_eq!(checked.kept[0].to.path, "server.ts");
    assert_eq!(checked.dropped, 4);
}

#[test]
fn an_answer_without_a_list_is_an_error() {
    assert!(check_fit_suggestions("no connections", read).is_err());
}
