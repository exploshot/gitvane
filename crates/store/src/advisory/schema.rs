diesel::table! {
    rejected_packages (ecosystem, name, identifier) {
        ecosystem -> Text,
        name -> Text,
        normalized_name -> Text,
        identifier -> Text,
        reason_code -> Text,
    }
}
