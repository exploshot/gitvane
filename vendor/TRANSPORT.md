# Vendored Git transport changes

## Redirects

`RemoteRedirect::None` rejects every HTTP redirect before parsing `Location`
or replaying a connection, in both native HTTP and WinHTTP. The advertised-tip
connection has an explicit redirect policy through
`Remote::connect_auth_with_checkpoint`; GitVane selects `None`. Credential scope
includes scheme, host and port, with no same-host exception for another port.

## Relative local remotes

Connecting a remote resolves a relative path against the repository that owns
it: its worktree, or its git directory when bare, before the transport is
chosen. The stored URL stays relative in `FETCH_HEAD` and the configuration. A
local push writes to the connected URL, so the push URL when one is set. A
detached remote keeps the process directory, as a clone does (NGG-3720).

An address without `://` is ssh only when its first colon comes before its first
slash, as in git. `git_fs_path_is_scp` decides it for the relative path rule and
for the transport. One character with a colon is a drive on Windows alone, so
`1:/srv/repo.git` is ssh on macOS and Linux. A clone of an ssh address never
takes a local folder of the same name (NGG-4409).

## UTF-8 callbacks

Certificate hostnames, updated reference names, push reference names and push
status messages are checked for valid UTF-8 before their Rust callbacks run.
Malformed text returns an error instead of panicking. Certificate passthrough
preserves normal TLS validation. `RemoteHead::name_bytes` exposes reference names
without the UTF-8 requirement of `RemoteHead::name`.

## Refspec tips

Fetch tip updates, `FETCH_HEAD` and opportunistic updates skip heads excluded by
negative refspecs, matching Git's behavior.

## SSH exec

The SSH feature builds libgit2's exec backend (`GIT_SSH_EXEC`) instead of
libssh2. `git_transport_ssh_exec` accepts per-operation command, environment,
working directory, upload-pack and receive-pack commands, cancellation polling,
stderr and exit observers. An operation without explicit exec options is
refused. Rust callers configure these through `RemoteCallbacks::ssh_exec`.

The partial-write loop advances its buffer after each write. URL paths are
percent-decoded while retaining `?` and `#`, the slash before `~` is dropped,
and control characters are refused. The Unix process implementation opens pipes
close-on-exec, closes the status pipe after startup and reaps a child that fails
to exec. SSH write failures retain their diagnostic through child shutdown;
writes after the session ends report end of file. `git_process_write`
keeps the `errno` of a failed write, which `git_error_set` clears, so a full
pipe makes the writer wait instead of ending the push.

## Objects a partial clone left out

`git_odb_set_missing_cb` (`Odb::set_missing_object_callback`) sets a callback
that may supply an object no backend holds. `git_odb_read` and
`git_odb_read_header` call it after the refreshed lookup failed, with no lock
held, and look once more when it reports success. Existence checks and lookups by
prefix never call it. While it is set, `git_object__is_valid` accepts a missing
tree or blob, so trees and index entries may name objects the clone left out.

`git_remote_set_omit_blobs` (`Remote::set_omit_blobs`) sends the `filter`
capability and `filter blob:none` when the server offers it, as git does when it
fetches a missing object. Blobs requested by id are still sent.

## Push connection

The advertisement connection idles while a push builds its pack, and a server
or proxy may close it. The receive-pack POST therefore opens a new connection
(`git_http_client_disconnect`) before its first byte. NTLM and Negotiate on the
server authenticate the connection itself and keep it; this build has neither.
A request
whose body has started is never repeated. WinHTTP is unchanged.

An OpenSSL stream keeps the error text of its socket, so a stalled or closed
connection is reported as such instead of `SSL error: syscall failure`.

## HTTP TLS trust

Native HTTP reads `http.sslCAInfo` and `http.sslCAPath` for the full request URL
without its query. It searches URL-scoped keys by trimming the request path,
then uses the unqualified key. Lookup duplicates the URL before trimming, so
neither the request nor the repository path changes. Key matching is case
insensitive where Git config keys are case insensitive. Sibling repository
paths do not inherit each other's keys.

`GIT_SSL_CAINFO` and `GIT_SSL_CAPATH` independently override the matching
configuration key, including scoped keys, except during checkpointed fetches.
Environment values are literal paths; configuration values use Git path
expansion. An environment override bypasses configuration lookup for that
location. Both temporary values and source buffers are freed on failure.

Each explicitly configured OpenSSL stream receives its own verification store.
It does not change the process-wide context or a proxy's trust. Explicit CA
locations disable Apple SecTrust fallback for that stream. Linux and macOS use
OpenSSL through `libgit2-sys/build.rs`; macOS also uses SecTrust when no explicit
CA locations are configured. Other TLS stream backends reject explicit CA
locations with `GIT_ERROR_SSL` and `GIT_EINVALID`.

Missing, unreadable, empty or malformed CA files fail before the handshake.
An empty CA location is an error. `http.sslVerify`, including false or empty
values, does not disable certificate verification.

Trust lookup records the selected configuration key or environment variable.
Location errors name that source; when both locations are loaded together, both
sources are named. Allocation errors keep their original diagnostics. GitVane's
`remote_guard.rs` preserves the scrubbed CA diagnostic in `Error::Git`.

For example, the discovery request for `https://localhost:P/repo.git` has the
path `/repo.git/info/refs?service=git-upload-pack`. With `P` standing for the
port and `K` for `sslCAInfo` or `sslCAPath`, lookup stops at the first key present:

1. `http.https://localhost:P/repo.git/info/refs.K`
2. `http.https://localhost:P/repo.git/info/.K`
3. `http.https://localhost:P/repo.git/info.K`
4. `http.https://localhost:P/repo.git/.K`
5. `http.https://localhost:P/repo.git.K`
6. `http.https://localhost:P/.K`
7. `http.https://localhost:P.K`
8. `http.K`

A different port uses distinct scoped keys. A sibling `repo.git-other` uses that
name in the first five keys and never tries `repo.git.K`. Receive-pack discovery
removes its query in the same way. A POST to `/repo.git/git-receive-pack` tries:

1. `http.https://localhost:P/repo.git/git-receive-pack.K`
2. `http.https://localhost:P/repo.git/.K`
3. `http.https://localhost:P/repo.git.K`
4. `http.https://localhost:P/.K`
5. `http.https://localhost:P.K`
6. `http.K`

## Proxies

`git_remote_http_proxy_config`, exposed as `Remote::http_proxy_config`, returns
the configured proxy without environment fallback. It checks a named remote's
proxy first, then URL-scoped HTTP configuration and the unqualified fallback.

GitVane's subtree fetch selects extra headers in configuration order, skipping
matches worse than the best host length, path length and then username match. An empty
selected value resets the list. Before fetching, Rust rejects malformed and
libgit2-reserved headers. Fetch errors retain transport diagnostics after
removing selected header values, their tokens and URL userinfo.

## Checkpoints

`git_remote_fetch_with_checkpoint` runs a fetch with a thread-scoped checkpoint.
The built-in POSIX socket stream polls it during DNS lookup, connect, read and
write; a negative callback result cancels the operation. An abandoned DNS lookup
finishes on a detached thread and frees its own state. Cancellation stops
address iteration and preserves its diagnostic during DNS lookup.

Checkpointed fetches ignore `GIT_SSL_CAINFO` and `GIT_SSL_CAPATH`. The separate
`git_remote_connect_with_checkpoint` API also supports cancellable handshakes,
including fetch, push and remote inspection, but honors those environment
variables. Both APIs restore the earlier thread-local checkpoint and trust
policy on return. Raw HTTP requests and responses are not traced while a
checkpoint is active.

Socket reads and writes wait only on `EAGAIN` or `EWOULDBLOCK`. Checkpoint waits
retry `EINTR` without resetting the remaining timeout counter. Checkpointed
fetches skip the second nonblocking setup; other fetches close the socket and
free resolved addresses if that setup fails.

## Refused access

When the first request of a connection answers 403 or 404 to a credential, the
credentials callback is asked once more for each such answer, with bit 30 (403)
or bit 29 (404) added to the allowed types. git2 names them
`CredentialType::ACCESS_DENIED` and `ACCESS_NOT_FOUND`. When the callback
declines, the error stays the HTTP status. The host, port and redirect rules of
the connection do not change.

`RepoBuilder::repository_create` sets `git_clone_options.repository_cb`, so that a
clone can start from a repository that already holds objects.

## apply.c

Removal patches apply their hunks too, and fail if any file contents remain.
A deletion therefore needs the whole working file to match. Applying to the
working directory refuses to overwrite an ignored file or a file where a parent
directory is needed.

## submodule.c

`git_submodule_update` clones into the folder inside the superproject's working
tree. Upstream passes the path relative to that tree to the clone, which then
checks and, on failure, empties that path below the process working directory.

## push.c

A pushed tag of a tree packs the tree with its content, as git does, not the
tree object alone.

## Build

`crates/git-engine/Cargo.toml` enables `vendored-libgit2`, preventing automatic
pkg-config substitution with an unpatched system library. The dependency build
script still allows the explicit `LIBGIT2_NO_VENDOR` override; leave it unset to
retain the patches.

The Rust bindings also expose checkout baseline and dry run, a checkout probe
that copies the options as a dry run, a progress callback that can stop a
checkout between files, repository-aware config files and in-memory config overlays, filters, `Odb::open_ext` for an objects directory,
and date parsing. `Repository::remote_anonymous_effective` creates a remote
without applying `url.<base>.insteadOf` again. Repository config context supports `onbranch` on macOS.
Loose per-worktree references are deleted in the worktree Git directory;
shallow roots are read from the common directory. Working-tree `.gitignore`
and `.gitattributes` symbolic links are not followed.

Upstream git2 0.22.0 already exposes `DiffDelta::similarity` and checks null
`matched_pathspec` values for the index. Upstream libgit2 2.0.0 includes the
worktree parenthesis fix in `repository.c`; these no longer need local patches.

## Provenance and checksums

The starting sources are the crates.io archives for git2 0.22.0 from
rust-lang/git2-rs and libgit2-sys 0.19.0+2.0.0, bundling libgit2 2.0.0.
The Rust crates retain their MIT / Apache-2.0 licenses; bundled libgit2 and other
third-party licenses are retained. `vendor/PINS.toml` records upstream revisions,
archive digests and per-file digests of the local patches. Compare the vendored
directories with these archives to inspect the delta.

Crates.io archive SHA-256:
- git2 0.22.0: `c497be5cd0f0d090cea6eb2dfc4a241900a884379509ab78d7cca2a30f5b8150`
- libgit2-sys 0.19.0+2.0.0: `0124c60fca92c1c21f68e342143c8f40e8731af94856c6bfde41ef0ee2de0750`

## When it can be removed

Remove a local patch only when an upstream release provides equivalent behavior
and the corresponding transport regression checks pass. Keep the remaining
patches and their bindings until their upstream equivalents are available too.

`ConfigEntry::origin_path` names the file a configuration value was read from.
