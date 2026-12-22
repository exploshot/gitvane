# Pinned Git transport dependency fixes

Vendored from the crates.io source archives already pinned by Cargo.lock:
- git2 0.22.0, rust-lang/git2-rs; MIT / Apache-2.0 licenses retained.
- libgit2-sys 0.19.0+2.0.0, libgit2 2.0.0; all bundled licenses retained.

NGG-143/144: RemoteRedirect::None now rejects every HTTP redirect before Location
parsing or connection replay in both native HTTP and WinHTTP. The advertised-tip
connection gains an explicit policy API and also uses None. The credential scope
remains scheme, host and port; no exception accepting same-host ports is taken.
NGG-145: certificate, ref-update and push-status callbacks reject malformed UTF-8
without dependency panics. The certificate callback preserves normal TLS validation.
NGG-146: external TLS integration tests exercise the actual patched transport.
NGG-807: fetch tip updates, FETCH_HEAD and opportunistic updates skip heads a
negative refspec excludes, as git does. `RemoteHead::name_bytes` exposes names
without the UTF-8 panic in `RemoteHead::name`.

NGG-4257 re-vendor onto git2 0.22.0 / libgit2 2.0.0 re-applies every fix above
plus the local API additions (build baseline and dry run, config file with
repository, filters, `Odb::open_ext` with an objects directory, macOS config
context with onbranch). Dropped because upstream 2.0 covers them:
- `DiffDelta::similarity` (upstream git2 0.22 exposes it).
- `Index` null `matched_pathspec` handling (upstream git2 0.22 checks it).
- The repository.c worktree parenthesis fix (upstream libgit2 2.0 fixed it).
- The merge.rs test literal rewrite (test-only, not a transport fix).

NGG-4301 builds SSH with libgit2's exec backend (`GIT_SSH_EXEC`) instead of
libssh2. `git_transport_ssh_exec` takes the command, environment, working
directory, pack commands and process observers per operation; an ssh operation
without them is refused. git2 exposes it as `RemoteCallbacks::ssh_exec`. It also
fixes the upstream partial-write loop in `ssh_exec.c`, which never advanced the
buffer. It sends ssh paths as git does (URL paths percent-decoded with `?` and
`#` kept, the slash before `~` dropped), refuses control characters in them, and `unix/process.c` opens every pipe close-on-exec, closes
the status pipe after a start and reaps a child that failed to exec.

The git-engine dependency enables vendored-libgit2 so pkg-config cannot silently
replace these fixes with an unpatched system library. Remove these fixes only
when upstream releases provide equivalent behavior and the transport tests pass.
The delta is audited by diffing vendor/git2 and vendor/libgit2-sys against the
archives below, and pinned per file in vendor/PINS.toml.

Crates.io archive SHA-256 (Cargo.lock):
- git2 0.22.0: `c497be5cd0f0d090cea6eb2dfc4a241900a884379509ab78d7cca2a30f5b8150`
- libgit2-sys 0.19.0+2.0.0: `0124c60fca92c1c21f68e342143c8f40e8731af94856c6bfde41ef0ee2de0750`
