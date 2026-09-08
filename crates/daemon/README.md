# GitVane daemon

This headless executable serves authenticated typed repository reads and mutations over a private, same-user Unix socket. It does not start SSH, register hosts, access the desktop keyring, or accept repository paths from clients.

Pass one absolute runtime-directory path to `gitvane-daemon`. Every directory component must be a real directory, not a symlink. The final directory must belong to the current user and have mode `0700`. It contains:

- `config.json`: owned regular file, mode `0600`, one hard link, at most 32 KiB.
- `token`: owned regular file, mode `0600`, one hard link, exactly 32 cryptographically random raw bytes. Provision the same bytes to the client through a secure channel. Do not pass them as arguments or log them.
- `gitvane.sock`: created by the daemon with mode `0600`. An existing socket is refused; it is never silently replaced.

Configuration version 1:

```json
{
  "version": 1,
  "repositories": [
    { "label": "Application", "path": "/absolute/path/to/repository" }
  ]
}
```

At most 16 repositories can be configured for automatic watching. Every configured repository must exist and be readable. Invalid entries refuse startup. Startup explicitly enrolls these exact roots; authenticated sessions receive fresh opaque IDs and configured labels. Catalogs contain no filesystem paths. Mutations use the same explicitly injected agent lease service and the existing engine preconditions. Credentials and fetch/push are not exposed. A sent mutation without a confirmed reply has an unknown outcome and is never automatically retried. Existing admissions stay tied to their original runtime generation, including after revocation and re-enrollment.

The daemon prints `GitVane daemon ready` only after binding successfully. `SIGINT` and `SIGTERM` stop admission, cancel sessions, wait for tracked backend workers to finish, then close connections and remove the owned socket. Native watch startup and cleanup also drain before the scheduler stops. Repository data is never deleted during shutdown.

The process tests exercise a real child executable and authenticated transport. The dependency test traverses the resolved normal/build Cargo graph, including external packages and selected features, and rejects desktop/keyring packages. CI must execute these tests before claiming release acceptance. SSH bootstrap, remote deployment and GUI host connection remain separate work.
