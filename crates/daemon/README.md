# GitVane daemon

This headless executable serves authenticated typed repository reads, mutations, and agent run controls over a private, same-user Unix socket. It does not register SSH hosts or access the desktop keyring. Agent run requests must target the selected repository grant.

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

Between 1 and 16 repositories can be configured for automatic watching. Every configured repository must exist and be readable. Invalid entries refuse startup. Startup explicitly enrolls these exact roots; authenticated sessions receive fresh opaque IDs and configured labels. Catalogs include each admitted repository's path. Mutations use the same explicitly injected agent lease service and the existing engine preconditions. Repository transport operations use the daemon's configured credential source. SSH authentication can use a host agent configured in `.config/gitvane/transport-credentials.json` under the daemon's inherited home directory; its version-1 object contains `version` and `sshAgentSocket`, and the socket must match `SSH_AUTH_SOCK`. The file uses the same private-file checks as `config.json` and is limited to 4 KiB. A sent mutation without a confirmed reply has an unknown outcome and is never automatically retried. Existing admissions stay tied to their original runtime generation, including after revocation and re-enrollment.

Standalone serving prints `GitVane daemon ready` only after binding successfully. `SIGINT`, `SIGTERM` and `SIGHUP` stop admission, cancel sessions, wait for tracked backend workers to finish, then close connections and remove the owned socket. Native watch startup and cleanup also drain before the scheduler stops. Repository data is never deleted during shutdown.

A local daemon's agent runs use the same app data directory as the GUI and `gv`, including the `GITVANE_DATA_DIR` override. An owned SSH-launched daemon keeps run data in `gitvane-data` under its private runtime base, beside the worker data. The daemon serves start, show, list, replay, pause, resume, and cancel through repository grants. Run records share durable state through the store facade; repository leases and fence checks prevent two hosts from controlling a live run. `gv --remote <runtime-directory> --grant <label> agent run ...` uses this host; an absent socket reports a typed unavailable run host. Bare `gv agent run` commands discover a local daemon for the selected repository under the private runtime base. When none serves the repository, `gv agent run start`, `author`, `resume` and the stop commands that need a live owner launch the packaged daemon with `--serve-local`; one host serves the repository and all its linked worktrees. It detaches from the terminal, keeps runs going after `gv` exits, removes its runtime directory on exit, and stops after about 15 minutes without an open client, a working run or queued work. A waiting (Idle) run does not keep it alive; the next host resumes watching for its wake-up. After an update a newer `gv` asks an older host (protocol 61 or later) to finish with `SIGUSR1`: it ends once its runs are done, and the newer version then takes over. `gv agent stop-host` ends the host and its runs at once and reports success only when they have ended. A host that serves a repository also settles a run whose owner died, as soon as the run is read or controlled. A pause, resume or cancel that a configured daemon refuses because a run host owns the run goes to that run host. A configured daemon that serves the repository is always used instead of a run host. The host inherits only a fixed list of environment variables, the `GITVANE_` settings and the names in the local-task launch profile's allowlist. Its log is `.gv-run-<32 hex digits>.log` in the runtime base; the digits are a hash of the repository's common Git directory. `gv agent run attach` and the desktop app follow, pause, resume and cancel its runs; `attach` also prints the live output, with credentials removed, from memory of the owning host (the last 256 KiB per run). `GITVANE_DAEMON_RUNTIME_BASE` selects another base; `GITVANE_DAEMON_RUNTIME_DIR` selects one runtime directory. A verified guest bundle from `GITVANE_RESOURCE_DIR` enables isolated run execution. Its guest gateway uses configured provider profiles.

The process tests exercise a real child executable and authenticated transport. The dependency test traverses the resolved normal/build Cargo graph, including external packages and selected features, and rejects desktop/keyring packages. CI must execute these tests before claiming release acceptance. Live SSH deployment and GUI connection acceptance need separate platform checks.

## Finite bootstrap preparation

Linux musl builds for x86-64 and ARM64 and macOS ARM64 builds expose `--prepare-bootstrap`; `--version` prints the package version without loading configuration. Preparation installs a verified immutable executable and creates a private session runtime. A successful `prepared` receipt does not mean a daemon is listening or authenticated.

Use a dedicated noninteractive input/output channel. Input is a four-byte big-endian JSON length, the strict schema-1 request JSON, 32 raw token bytes, then EOF. The request and receipt codecs in `shared-types::daemon_bootstrap` enforce field, path and byte limits. Never put the token in arguments or logs. Input has a five-second idle deadline and a sixty-second total deadline. Output has a five-second deadline; filesystem operations do not have those deadlines.

The staged executable must be an owned regular file with exactly mode `0700` and one hard link. Keep that link until preparation snapshots the running inode. Home and runtime directories must satisfy the validated ownership, mode and no-symlink ancestry rules. Publication requires filesystem support for a no-replace rename (`renameat2(RENAME_NOREPLACE)` on Linux). Unsupported filesystems fail without replacing existing artifacts.

A permanent installation lock refuses concurrent preparation immediately. The eventual coordinator must distinguish its own session lifecycle before retrying; preparation does not retry automatically. Handled failures and TERM/INT/HUP clean only recorded attempt resources while preserving published artifacts. SIGKILL, power loss and stalled filesystem calls are outside that cleanup guarantee; crash recovery remains separate lifecycle work. The provider connection coordinator composes discovery, staging, preparation and owned serving.

## Serving for a connection owner

`--serve-owned <absolute runtime directory>` serves a prepared runtime while its owner keeps a dedicated pipe or socket on stdin open. Regular files, devices and a closed stdin are refused before runtime ownership is claimed. EOF requests graceful shutdown; unexpected input reports a typed error and also shuts down. It writes readiness on stdout after binding the authenticated listener. SSH launch supplies a fresh nonce in `GITVANE_READY_NONCE`, and the owner waits for that exact nonce in the readiness line before forwarding a connection.

Both serving modes hold an exclusive lock on the retained token inode, so competing launches refuse without deleting the active runtime. Owned mode requires private ancestry and exactly the original config and token before claiming the directory. It retains ownership through backend drain and executor shutdown, then removes only the matching socket, config, token and empty runtime. Replaced files, unexpected children or uncertain drain preserve recovery state and report failure. A retained socket prevents automatic reuse of that runtime; recovery must first establish that its previous owner is gone. Standalone serving retains its supplied config, token and directory.

The SSH connection owner lives in `crates/providers/remote`, with desktop coordination in `crates/gitvane-core/src/remote_connections.rs`. Shutdown has no whole-operation deadline for stalled filesystem or backend work; the provider launcher reports cleanup uncertainty if it forcibly terminates the process.

## Worker profiles

Both serving modes load one operator-provisioned catalog at startup, before the runtime is claimed: `$HOME/.config/gitvane/worker-profiles.json`. `HOME` comes only from the daemon's inherited process environment. Requests, `config.json`, bootstrap input and the managed home never name, create or write the catalog. The catalog is an application protocol boundary between clients and installed commands; it is not a defense against the SSH account itself.

An unset `HOME`, or a missing `.config`, `gitvane` directory or catalog, means no configured profiles: profile lists are empty, launches are refused, and repository reads, mutations and lease control keep working. A relative `HOME` or an existing unsafe or malformed catalog refuses startup. Changes take effect on the next daemon start.

Every component is opened without following symlinks. Ancestors follow the owned-runtime rules: owned by root or the daemon user, and a group- or other-writable ancestor must be a root-owned sticky directory whose child is private to the daemon user. Ordinary `0755` home and `.config` directories are accepted. `gitvane` must belong to the daemon user with mode `0700`. The catalog must be an owned regular file with mode `0600`, one hard link and at most 64 KiB.

Catalog version 2 rejects unknown fields. It holds at most 32 profiles with unique IDs.
IDs use lowercase ASCII letters, digits and `-`. Only the ID and label are sent to
clients. `command` selects a supported guest command: `sh`, `git`, `node`, `python3`,
`claude` or `codex`. Arbitrary host executable paths are refused. Arguments and
uniquely named environment variables are validated by `WorkerProcessProfile`.

Workers run inside a microVM through the contained worker backend, using a verified
guest bundle. The command must be available in that bundle and its installed layers.
A launch takes a repository lease; cancellation keeps that lease occupied until the
worker stops and drains. Do not put secrets in arguments or environment values.

This entry runs the guest Git version command:

```json
{
  "version": 2,
  "profiles": [
    {
      "id": "git-version",
      "label": "Guest Git version",
      "command": "git",
      "arguments": ["--version"],
      "environment": []
    }
  ]
}
```

Create `.config` only when it is missing, with an explicit mode, so a group-writable umask cannot make it unsafe; an existing `.config` is left as it is. Then create the private directory and install the catalog:

```sh
[ -d "$HOME/.config" ] || mkdir -m 0755 "$HOME/.config"
mkdir -m 0700 "$HOME/.config/gitvane"
install -m 0600 worker-profiles.json "$HOME/.config/gitvane/worker-profiles.json"
```
