use shared_types::LanguageChoice;
use texts::{Language, language, set_language};

const ENGLISH_TAG: &str = "en";
const GERMAN_TAG: &str = "de";
const TAG_SEPARATORS: [char; 3] = ['-', '_', '.'];

pub fn resolve(choice: LanguageChoice, system: Option<&str>) -> Language {
    let tag = match choice {
        LanguageChoice::System => system.and_then(|locale| locale.split(TAG_SEPARATORS).next()),
        LanguageChoice::En => Some(ENGLISH_TAG),
        LanguageChoice::De => Some(GERMAN_TAG),
    };
    if tag == Some(GERMAN_TAG) { Language::German } else { Language::English }
}

pub fn apply(choice: LanguageChoice) -> bool {
    let next = resolve(choice, sys_locale::get_locale().as_deref());
    let changed = next != language();
    set_language(next);
    gpui_component::set_locale(match next {
        Language::English => ENGLISH_TAG,
        Language::German => GERMAN_TAG,
    });
    changed
}
