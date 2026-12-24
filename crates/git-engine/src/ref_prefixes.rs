pub(crate) const LOCAL_BRANCH_REF_PREFIX: &str = "refs/heads/";
pub(crate) const REMOTE_BRANCH_REF_PREFIX: &str = "refs/remotes/";

// NGG-4364: discard/undo refs only protect objects from gc, never reachable.
pub(crate) fn is_recovery_ref(name: &str) -> bool {
    is_recovery_ref_bytes(name.as_bytes())
}

pub(crate) fn is_recovery_ref_bytes(name: &[u8]) -> bool {
    name.starts_with(crate::discard::DISCARD_REF_PREFIX.as_bytes())
        || name.starts_with(crate::undo::UNDO_REF_PREFIX.as_bytes())
}
