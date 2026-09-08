# Workspace runtime

Shared in-process execution services for GitVane desktop and the planned headless
workspace daemon (NGG-241). This crate currently provides the commit graph cache
and bounded Git job scheduler. It does not provide a daemon or remote transport.

The desktop adapters in `src-tauri/src/graph_cache.rs` and
`src-tauri/src/ipc/dispatch/jobs.rs` retain their existing public interfaces. The
scheduler requires an active Tokio runtime and returns typed `shared-errors`;
only the desktop adapter converts failures to `IpcError`.

Repository enrollment and execution-time grant checks remain in the desktop
repository dispatcher. The generic scheduler is not an authorization boundary.
A future daemon router must authenticate sessions and enforce repository grants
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
