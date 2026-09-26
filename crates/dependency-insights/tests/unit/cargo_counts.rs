use std::cell::Cell;

thread_local! {
    static MANIFEST: Cell<usize> = const { Cell::new(0) };
    static LOCKFILE: Cell<usize> = const { Cell::new(0) };
}

pub(super) fn increment_manifest() {
    MANIFEST.with(|count| count.set(count.get() + 1));
}

pub(super) fn increment_lockfile() {
    LOCKFILE.with(|count| count.set(count.get() + 1));
}

pub(super) fn reset() {
    MANIFEST.with(|count| count.set(0));
    LOCKFILE.with(|count| count.set(0));
}

pub(super) fn counts() -> (usize, usize) {
    (MANIFEST.with(Cell::get), LOCKFILE.with(Cell::get))
}
