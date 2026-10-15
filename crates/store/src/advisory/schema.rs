diesel::table! {
    sync_provenance (ecosystem) {
        ecosystem -> Text,
        revision -> Text,
        fetched_at -> BigInt,
    }
}

diesel::table! {
    advisories (ecosystem, identifier) {
        ecosystem -> Text,
        identifier -> Text,
        summary -> Text,
        severity_json -> Text,
        links_json -> Text,
        source_licence -> Text,
        withdrawn -> Bool,
    }
}

diesel::table! {
    affected_packages (ecosystem, identifier, name) {
        ecosystem -> Text,
        identifier -> Text,
        name -> Text,
        fixed_versions_json -> Text,
        affected_versions_json -> Text,
        normalized_name -> Text,
    }
}

diesel::table! {
    affected_ranges (ecosystem, identifier, name, ordinal) {
        ecosystem -> Text,
        identifier -> Text,
        name -> Text,
        ordinal -> BigInt,
        introduced -> Text,
        fixed -> Nullable<Text>,
        kind -> Text,
        last_affected -> Nullable<Text>,
        range_limit -> Nullable<Text>,
        normalized_name -> Text,
    }
}

diesel::table! {
    aliases (ecosystem, identifier, alias) {
        ecosystem -> Text,
        identifier -> Text,
        alias -> Text,
    }
}

diesel::table! {
    rejected_packages (ecosystem, name, identifier) {
        ecosystem -> Text,
        name -> Text,
        normalized_name -> Text,
        identifier -> Text,
        reason_code -> Text,
    }
}

diesel::joinable!(advisories -> sync_provenance (ecosystem));

diesel::allow_tables_to_appear_in_same_query!(
    sync_provenance,
    advisories,
    affected_packages,
    affected_ranges,
    aliases,
    rejected_packages,
);
