use std::fs;
use std::path::Path;

use texts::{Entry, Label, Language, Text, generate, parse, set_language};

const LOCALE_ROOTS: [&str; 3] = ["locales", "../cli/locales", "../gitvane-gpui/locales"];
const ENTRY: Entry = Entry { key: "greeting", english: "Hello", german: "Hallo" };

const COUNTED: &str = "files = { $folder }: { $count ->\n    [one] { $count } file\n   *[other] { $count } files\n }\n";

fn keys(root: &str, language: &str) -> Vec<(String, Vec<String>)> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join(root).join(language);
    let mut files: Vec<_> =
        fs::read_dir(folder).unwrap().map(|entry| entry.unwrap().path()).collect();
    files.sort();
    files
        .iter()
        .map(|path| {
            let messages = parse(&fs::read_to_string(path).unwrap()).unwrap();
            assert!(!messages.is_empty(), "{}", path.display());
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            (name, messages.into_keys().collect())
        })
        .collect()
}

#[test]
fn german_has_the_same_keys_as_english_in_every_file() {
    for root in LOCALE_ROOTS {
        let english = keys(root, "en");
        assert!(!english.is_empty(), "{root}");
        assert_eq!(english, keys(root, "de"), "{root}");
    }
}

#[test]
fn a_missing_translation_shows_english() {
    let code = generate("greeting = Hello\n", "").unwrap();
    assert!(code.contains(r#"english: "Hello", german: "Hello""#), "{code}");
}

#[test]
fn a_plural_takes_a_number_and_arguments_keep_the_english_order() {
    let german = "files = { $count ->\n    [one] { $count } Datei in { $folder }\n   *[other] { $count } Dateien in { $folder }\n }\n";
    let code = generate(COUNTED, german).unwrap();
    assert!(
        code.contains(
            "pub fn files(folder: impl ::std::fmt::Display, count: impl ::texts::Number)"
        ),
        "{code}"
    );
    assert!(code.contains("if ::texts::Number::is_one(count)"), "{code}");
    assert!(code.contains("{count} Dateien in {folder}"), "{code}");
}

#[test]
fn a_wrong_translation_or_file_is_refused() {
    let english = "greeting = Hello { $name }\n";
    for german in ["other = Hallo\n", "greeting = Hallo { $nmae }\n", COUNTED] {
        assert!(generate(english, german).is_err(), "{german}");
    }
    for source in [
        "greeting = Hello\ngreeting = Again\n",
        "greeting = Hello { $name\n",
        "files = { $count ->\n    [one] one\n }\n",
        "Greeting = Hello\n",
        "greeting =\n",
    ] {
        assert!(parse(source).is_err(), "{source}");
    }
}

#[test]
fn a_text_follows_the_language() {
    let text = Text::new(&ENTRY);
    assert_eq!(text.as_str(), "Hello");
    set_language(Language::German);
    assert_eq!(text.to_owned(), "Hallo");
    set_language(Language::English);
}

#[test]
fn a_label_keeps_the_key_behind_the_shown_text() {
    let label = Label::from(Text::new(&ENTRY));
    assert_eq!(label, Label::from(Text::new(&ENTRY)));
    assert_ne!(label, Label::from("Hello"));
}

#[test]
fn an_info_text_is_three_attributes() {
    let english = "about =\n    .what = One\n    .change = Two\n    .default = Three\n";
    let code = generate(english, "").unwrap();
    assert!(code.contains("ABOUT: [::texts::Text; 3] = [ABOUT_WHAT, ABOUT_CHANGE, ABOUT_DEFAULT]"));
    for source in [
        "about =\n    .what = One\n    .change = Two\n",
        "about =\n    .change = Two\n    .what = One\n    .default = Three\n",
    ] {
        assert!(parse(source).is_err(), "{source}");
    }
}

#[test]
fn a_text_may_start_with_a_dot() {
    let english = "separator = .\nplace = .gitvane/preview.yaml\n";
    let code = generate(english, "").unwrap();
    assert!(code.contains(r#"english: ".""#));
    assert!(code.contains(r#"english: ".gitvane/preview.yaml""#));
}

#[test]
fn equal_plural_forms_are_generated_without_a_choice() {
    let english = "lost = { $count ->\n    [one] Lost\n   *[other] Lost\n}\n";
    assert!(!generate(english, "").unwrap().contains("is_one"));
}

#[test]
fn a_brace_is_written_as_a_quoted_placeable() {
    let english = "brace = No ${\"{\"}name{\"}\"}.\n";
    assert!(generate(english, english).unwrap().contains("No ${name}."));
}
