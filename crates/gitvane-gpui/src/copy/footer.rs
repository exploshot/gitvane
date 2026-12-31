use crate::symbols::REMOTE_SEPARATOR;

pub fn footer_remote_repository(name: &str, location: &str) -> String {
    format!("{name} {REMOTE_SEPARATOR} {location}")
}

pub fn fetch_age(stamp: Option<i64>) -> String {
    match stamp {
        Some(stamp) => super::repository_fetched(crate::model::times::relative_long(
            crate::model::times::epoch_seconds(std::time::SystemTime::now()),
            stamp,
        )),
        None => super::NOT_FETCHED_YET.to_owned(),
    }
}
