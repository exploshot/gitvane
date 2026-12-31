pub fn release_group_title(kind: &str, scope: Option<&str>) -> String {
    match scope {
        Some(scope) => format!("{kind} ({scope})"),
        None => kind.to_owned(),
    }
}
