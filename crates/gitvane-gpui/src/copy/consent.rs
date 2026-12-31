pub fn consent_cleanup(removed_after_launch: bool, may_remain: bool) -> &'static str {
    match (removed_after_launch, may_remain) {
        (true, true) => super::CONSENT_CLEANUP_REMOVED_AND_MAY_REMAIN.as_str(),
        (true, false) => super::CONSENT_CLEANUP_REMOVED.as_str(),
        (false, true) => super::CONSENT_CLEANUP_MAY_REMAIN.as_str(),
        (false, false) => super::CONSENT_CLEANUP_NONE.as_str(),
    }
}

pub fn consent_scope(destination: &str, host_key_read: bool) -> String {
    let lifetime = if host_key_read {
        super::CONSENT_REMEMBERED.as_str()
    } else {
        super::CONSENT_ONE_CONNECTION.as_str()
    };
    super::consent_scope_line(destination, lifetime)
}
