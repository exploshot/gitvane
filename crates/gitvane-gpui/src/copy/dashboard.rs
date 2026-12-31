pub fn queue_meta(source: &str, age: Option<&str>) -> String {
    match age {
        Some(age) => format!("{source} \u{b7} {age}"),
        None => source.to_owned(),
    }
}
