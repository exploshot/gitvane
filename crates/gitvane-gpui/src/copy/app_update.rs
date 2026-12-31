use super::UPDATE_BUSY_OTHER;

pub fn update_last_checked(age: &str, outcome: Option<&str>) -> String {
    match outcome {
        Some(outcome) => super::update_checked_outcome(outcome, age),
        None => super::update_checked_age(age),
    }
}

pub fn update_busy(holders: &str) -> String {
    let holders = match holders.is_empty() {
        true => UPDATE_BUSY_OTHER.as_str(),
        false => holders,
    };
    super::update_close_holders(holders)
}
