# Headless remote read transport

This provider-layer crate exposes an authenticated WebSocket connection over an already-connected,
same-user Unix domain socket. It neither binds a public TCP listener nor enables a desktop remote
workspace. SSH bootstrap must provision a private socket and a fresh bearer secret through a
protected channel; never place that secret in command arguments or logs.

Authentication happens during HTTP upgrade. The JSON hello and session identifiers only bind
protocol messages to that authenticated connection. The pinned tungstenite handshake parser limits
HTTP headers to 64 KiB; handshake and write deadlines also bound stalled peers.

`ReadHandler` is a read-only integration boundary. Its session callbacks must be nonblocking;
`session_closed` must revoke session-owned grants and cannot fail. `resolve_grant` must resolve a
session/incarnation-bound opaque grant to an existing admission, and `execute` must use that original
admission and revalidate it inside the scheduled worker. Looking up a path and issuing a fresh
admission would permit a stale grant to inherit a later enrollment.

Handlers must connect `Cancellation` to the runtime scheduler's job cancellation. Dropping the
transport does not prove a blocking read stopped. Global count and byte permits remain owned by
the spawned handler until it actually finishes, including after disconnect. The handler is never
aborted by the transport. No mutation dispatch, reconnect, or automatic request replay is exposed.

The runtime read registry should supply the operation and result types, including its operation
match check. Bootstrap, daemon process lifecycle, admission mapping, desktop dispatch, invalidation
events and remote workspace UI remain separate integration work.
