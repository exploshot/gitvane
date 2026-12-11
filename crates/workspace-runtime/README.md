# Workspace runtime

Shared in-process execution services for the GPUI desktop app (`crates/gitvane-gpui`),
the headless `gitvane-daemon` and the `gv` CLI. The crate provides the commit graph
cache, the bounded Git job scheduler, repository and agent leases, and the typed
repository read and mutation operations the three binaries share. It has no
transport of its own; the daemon serves these operations over its Unix socket.

The scheduler requires an active Tokio runtime and returns typed `shared-errors`.

Repository enrollment and execution-time grant checks belong to the caller. The generic scheduler is not an authorization boundary.
A daemon router must authenticate sessions and enforce repository grants
before submitting work, then recheck those grants when queued work starts.
Never expose the scheduler directly as an arbitrary remote operation executor.

Cancellation preserves the existing behavior: queued work can be refused before
execution, reads cooperate at checkpoints, and mutations drain to a safe boundary.
Dropping a caller does not imply that a started mutation was undone. Results,
admission, worker pools and retained job records remain bounded.

The crate has no desktop or provider dependency. Cache behavior and scheduler
regressions run under the repository's Make/Dagger verification workflow; the
workspace dependency audit covers direct dependencies and workspace paths, not
all third-party transitive features of a future daemon binary.
