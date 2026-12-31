use super::{FORGE_FOLDER, WIZARD_CHOOSE_TITLE, WIZARD_DESTINATION_TITLE, WIZARD_WELCOME_TITLE};

use crate::model::WizardStep;

pub fn forge_clone_target(folder: &str, name: &str) -> String {
    format!("{FORGE_FOLDER} {}", super::home_relative(std::path::Path::new(folder).join(name)))
}

pub fn wizard_title(step: WizardStep) -> ::texts::Text {
    match step {
        WizardStep::Welcome => WIZARD_WELCOME_TITLE,
        WizardStep::Choose => WIZARD_CHOOSE_TITLE,
        WizardStep::Destination => WIZARD_DESTINATION_TITLE,
    }
}

pub fn forge_stars(stars: u64) -> String {
    format!("★ {stars}")
}

pub fn forge_account_label(kind: &str, login: &str) -> String {
    format!("{kind} · {login}")
}
