use gitvane_core::fit_suggestions::{
    CheckedSuggestions, check_fit_suggestions, kept_under, merge_fit_suggestions,
};
use shared_types::{FitPlace, FitSuggested, FitSuggestion, FitVerdict, StoredFitSuggestions};
use texts::Language;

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

#[test]
fn removed_and_confirmed_suggestions_survive_asking_again() {
    let place = |line| FitPlace { path: "a.rs".to_owned(), line, text: "name".to_owned() };
    let suggestion = |line| FitSuggestion {
        from: place(line),
        to: place(line + 1),
        agreement: "name".to_owned(),
    };
    let previous = StoredFitSuggestions {
        found: vec![
            FitSuggested { suggestion: suggestion(1), verdict: FitVerdict::Removed },
            FitSuggested { suggestion: suggestion(2), verdict: FitVerdict::Confirmed },
            FitSuggested { suggestion: suggestion(3), verdict: FitVerdict::Open },
        ],
        ..StoredFitSuggestions::default()
    };
    let checked =
        CheckedSuggestions { kept: vec![suggestion(1), suggestion(2), suggestion(4)], dropped: 0 };

    let merged = merge_fit_suggestions(Some(previous), checked);

    let verdicts = merged.found.iter().map(|one| (one.suggestion.from.line, one.verdict));
    assert_eq!(
        verdicts.collect::<Vec<_>>(),
        [(1, FitVerdict::Removed), (2, FitVerdict::Confirmed), (4, FitVerdict::Open)]
    );
}

#[test]
fn suggestions_in_another_language_are_kept_apart() {
    assert_eq!(kept_under("abc", Language::English), "abc");
    assert_eq!(kept_under("abc", Language::German), "abc:de");
}
