# Headless remote transport

This provider-layer crate exposes an authenticated WebSocket connection over an already-connected,
same-user Unix domain socket. It neither binds a public TCP listener nor enables a desktop remote
workspace. SSH bootstrap must provision a private socket and a fresh bearer secret through a
protected channel; never place that secret in command arguments or logs.

Authentication happens during HTTP upgrade. The JSON hello and session identifiers only bind
protocol messages to that authenticated connection. The pinned tungstenite handshake parser limits
HTTP headers to 64 KiB; handshake and write deadlines also bound stalled peers.

`ReadHandler` is the repository operation integration boundary. Its session callbacks must be nonblocking;
`session_closed` must revoke session-owned grants and cannot fail. `resolve_grant` must resolve a
session/incarnation-bound opaque grant to an existing admission, and `execute` must use that original
admission and revalidate it inside the scheduled worker. Looking up a path and issuing a fresh
admission would permit a stale grant to inherit a later enrollment.

Handlers must connect `Cancellation` to the runtime scheduler's job cancellation. Dropping the
transport does not prove a blocking read stopped. Global count and byte permits remain owned by
the spawned handler until it actually finishes, including after disconnect. The handler is never
aborted by the transport. An attempted mutation whose outcome cannot be confirmed returns
`OutcomeUnknown`; the client does not automatically replay it.

The runtime registry supplies operation and result types, including their operation match check.
Desktop connection ownership, dispatch and remote workspace UI remain separate integration work.

`RemoteClient::close` enqueues a close request. `shutdown` retains and joins the socket driver,
preserving its original error and settling pending replies. Cancelling a shutdown waiter leaves the
handle available to a later waiter; only one caller observes the terminal result. Client shutdown
does not establish that remote workers have drained.

`SshDaemonLauncher` starts an actually prepared daemon with `--serve-owned`, retains its stdin owner
channel, continuously drains bounded output and supervises the direct SSH child. It requires the
daemon to echo a fresh launch nonce after binding; unrelated shell output cannot signal readiness.
Explicit shutdown sends owner EOF and observes exit and pipe cleanup; a
forced exit or timeout reports uncertainty. Drop requests cleanup on the live Tokio runtime but
cannot report completion. A timed-out observer leaves the supervisor responsible for reaping;
there is no OS-level bounded-reaping guarantee.

The native musl `ssh_owned_process` test composes real preparation, the retained launcher through a
local SSH shim, an authenticated exact-SHA read, client join and owned runtime cleanup. It preserves
the installed artifact and unrelated files. This is local process evidence, not live SSH or desktop
connection acceptance.

`discover_ssh_host` selects a supported Linux or macOS utility and architecture profile after
deployment consent, using strict SSH host-key policy. `discover_ssh_host_for_consent` performs
read-only discovery before consent so the approval request can name the exact runtime path.
Discovery also checks `~/.gitvane/bin/<sha256>` for each artifact of the host target and reports
an installed copy whose owner, mode, length and checksum match. `stage_daemon` reuses that copy
without upload or probe; otherwise it uploads an immutable verified artifact snapshot into an
exclusive private directory, checks its remote length and checksum, and runs its probe before handoff.
Capabilities remain bound to their SSH destination. The staged owner checks recorded identities
before cleanup and preserves replaced or unknown files. This stage creates no runtime token and
does not start the daemon; preparation and desktop connection coordination remain separate work.
