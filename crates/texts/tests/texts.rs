use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

use shared_errors::{
    Error, ErrorClass, HostFailureCause, HostOperation, HostPredicate, MicroVmStage,
    ReleaseRejection, canonical_error_code,
};
use shared_types::branch_integration::BranchIntegrationBlockReason;
use texts::errors::{error_note, slug};
use texts::{
    Entry, Label, Language, Text, generate, outcomes, parse, sentences, set_language, words,
};

const LOCALE_ROOTS: [&str; 4] =
    ["locales", "locales/core", "../cli/locales", "../gitvane-gpui/locales"];
const NOTES_FILE: &str = "locales/errors/de.ftl";
const WORD_FILES: [&str; 2] = ["locales/words/de.ftl", "locales/words/en.ftl"];
const FEWEST_NOTES: usize = 800;
const APPS: [&str; 2] = ["cli", "gitvane-gpui"];
const SENTENCE_SOURCES: [&str; 17] = [
    "agent-mcp",
    "agents",
    "cli",
    "companion-client",
    "daemon",
    "daemon-binding",
    "dependency-insights",
    "engine/git",
    "engine/shared",
    "gitvane-core",
    "gitvane-gpui",
    "providers",
    "review-analysis",
    "shared-errors",
    "shared-types",
    "store",
    "workspace-runtime",
];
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
    let moved_away = BranchIntegrationBlockReason::CheckedOutElsewhere {
        branch_ref: "refs/heads/a".into(),
        path: "/A \"B\"".into(),
    };
    let missing = Error::MergeConflict { head_oid: "1".into(), paths: vec!["a".into()] };
    let moved = ReleaseRejection::Moved { ref_name: "main".into() };
    let step = MicroVmStage::Mount;
    let link = HostFailureCause::new(HostOperation::Scan, step, HostPredicate::GitDataLink)
        .at_path(b"docs");
    assert_eq!(text.as_str(), "Hello");
    assert_eq!(sentences::of(&missing), None);
    let elsewhere = r#"checked out elsewhere (branch ref: "refs/heads/a", path: "/A \"B\"")"#;
    assert_eq!(words(&Some(&moved_away)), elsewhere);
    assert_eq!(outcomes::release_rejection(&moved), moved.to_string());
    assert_eq!(outcomes::host_failure(&link), link.to_string());
    set_language(Language::German);
    assert_eq!(text.to_owned(), "Hallo");
    assert!(words(&[moved_away]).starts_with("[woanders ausgecheckt ("));
    let conflict = sentences::of(&missing).unwrap();
    assert!(conflict.starts_with("Der Merge hält wegen Konflikten in a an."), "{conflict}");
    let full = sentences::of(&Error::Validation { reason: "the disk is full".into() });
    assert_eq!(full.as_deref(), Some("Die Festplatte ist voll."));
    let moved = outcomes::release_rejection(&moved);
    assert_eq!(moved, "main wurde seit der Freigabe verschoben.");
    let link = outcomes::host_failure(&link);
    assert!(link.ends_with("Der Link `docs` zeigt in die Git-Daten des Runs."), "{link}");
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

fn collect_sentences(folder: &Path, found: &mut String) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_sentences(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push_str(&slug(&fs::read_to_string(&path).unwrap()));
            found.push('-');
        }
    }
}

#[test]
fn every_german_note_belongs_to_an_error_code_or_a_sentence_in_the_source() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let notes = parse(&fs::read_to_string(root.join(NOTES_FILE)).unwrap()).unwrap();
    assert!(notes.len() >= FEWEST_NOTES, "{}", notes.len());
    let mut sentences = String::new();
    for source in SENTENCE_SOURCES {
        collect_sentences(&root.join("..").join(source).join("src"), &mut sentences);
    }
    for app in APPS {
        let path = root.join("..").join(app).join("locales/sentences/en/sentences.ftl");
        for message in parse(&fs::read_to_string(path).unwrap()).unwrap().values() {
            sentences.push_str(&slug(&format!("{message:?}").replace("Literal", "")));
            sentences.push('-');
        }
    }
    let unknown: Vec<_> = notes
        .keys()
        .filter(|key| canonical_error_code(&key.replace('-', "_")).is_none())
        .filter(|key| !sentences.contains(&format!("{key}-")))
        .collect();
    assert!(unknown.is_empty(), "{unknown:?}");
    for file in WORD_FILES {
        let words = parse(&fs::read_to_string(root.join(file)).unwrap()).unwrap();
        assert!(!words.is_empty(), "{file}");
        let unknown: Vec<_> = words
            .keys()
            .filter(|key| !sentences.contains(&format!("-{}-", key.replace('-', ""))))
            .filter(|key| !sentences.contains(&format!("-{key}-")))
            .collect();
        assert!(unknown.is_empty(), "{unknown:?}");
    }
}

#[test]
fn a_sentence_has_its_own_note_before_the_code() {
    let refused = ErrorClass::Refused;
    let full = error_note("validation", refused, "the disk is full");
    assert_eq!(full, "Die Festplatte ist voll.");
    assert_eq!(error_note("tag_exists", refused, "unknown"), "Den Tag gibt es bereits.");
}

fn messages(root: &str, language: &str) -> BTreeMap<String, String> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join(root).join(language);
    fs::read_dir(folder)
        .unwrap()
        .flat_map(|entry| parse(&fs::read_to_string(entry.unwrap().path()).unwrap()).unwrap())
        .map(|(key, message)| (key, format!("{message:?}")))
        .collect()
}

#[test]
fn no_two_keys_carry_the_same_text_in_both_languages() {
    let mut keys: BTreeMap<(String, Option<String>), Vec<String>> = BTreeMap::new();
    let mut homes: BTreeMap<String, Vec<&str>> = BTreeMap::new();
    for root in LOCALE_ROOTS {
        let (english, german) = (messages(root, "en"), messages(root, "de"));
        assert!(!english.is_empty(), "{root}");
        for key in english.keys() {
            homes.entry(key.clone()).or_default().push(root);
        }
        for (key, text) in english.into_iter().filter(|(key, _)| !key.contains('.')) {
            let translated = german.get(&key).cloned();
            keys.entry((text, translated)).or_default().push(format!("{root}: {key}"));
        }
    }
    keys.retain(|_, same| same.len() > 1);
    let same: Vec<_> = keys.into_values().collect();
    assert!(same.is_empty(), "one key is enough for each of {same:?}");
    homes.retain(|_, roots| roots.len() > 1);
    assert!(homes.is_empty(), "a key belongs to one folder: {homes:?}");
}
