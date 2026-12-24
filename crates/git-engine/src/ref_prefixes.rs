pub(crate) const LOCAL_BRANCH_REF_PREFIX: &str = "refs/heads/";
pub(crate) const REMOTE_BRANCH_REF_PREFIX: &str = "refs/remotes/";
pub(crate) const DISCARD_REF_PREFIX: &str = "refs/ngg/discard/";
pub(crate) const UNDO_REF_PREFIX: &str = "refs/ngg/undo/";
pub(crate) const RECOVERY_REF_PREFIXES: [&str; 2] = [DISCARD_REF_PREFIX, UNDO_REF_PREFIX];

// NGG-4364: discard/undo refs only protect objects from gc, never reachable.
pub(crate) fn is_recovery_ref(name: &str) -> bool {
    is_recovery_ref_bytes(name.as_bytes())
}

pub(crate) fn is_recovery_ref_bytes(name: &[u8]) -> bool {
    RECOVERY_REF_PREFIXES.iter().any(|prefix| name.starts_with(prefix.as_bytes()))
}
