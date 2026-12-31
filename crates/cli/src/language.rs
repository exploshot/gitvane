use shared_errors::Error;
use shared_types::LanguageChoice;
use texts::Language;
use workspace_runtime::app_data::app_data_dir;

const LOCALE_VARIABLES: [&str; 3] = ["LC_ALL", "LC_MESSAGES", "LANG"];
const GERMAN: &str = "de";
const LANGUAGE_OPERATION: &str = "cli_language_setting";
const LOCALE_SEPARATORS: [char; 3] = ['_', '.', '@'];

pub fn language_of(variable: impl Fn(&str) -> Option<String>) -> Language {
    let locale = LOCALE_VARIABLES.into_iter().filter_map(variable).find(|value| !value.is_empty());
    match locale.as_deref().and_then(|value| value.split(LOCALE_SEPARATORS).next()) {
        Some(GERMAN) => Language::German,
        _ => Language::English,
    }
}

pub fn system_language() -> Language {
    language_of(|name| std::env::var(name).ok())
}

pub fn chosen_language() -> Result<Language, Error> {
    Ok(match stored_choice()? {
        LanguageChoice::System => system_language(),
        LanguageChoice::En => Language::English,
        LanguageChoice::De => Language::German,
    })
}

fn stored_choice() -> Result<LanguageChoice, Error> {
    let directory = app_data_dir()?;
    if !store::durable_engine_path(&directory).try_exists().map_err(unreadable)? {
        return Ok(LanguageChoice::System);
    }
    let settings = store::get_app_settings(&store::open_peer_sql_store(&directory)?)?;
    Ok(match settings {
        Some(settings) => settings.general.language,
        None => LanguageChoice::System,
    })
}

fn unreadable(error: std::io::Error) -> Error {
    Error::Repo { operation: LANGUAGE_OPERATION, path: None, detail: error.to_string() }
}
