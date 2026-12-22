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

The git-engine dependency enables vendored-libgit2 so pkg-config cannot silently
replace these fixes with an unpatched system library. Remove these fixes only
when upstream releases provide equivalent behavior and the transport tests pass.
The delta is audited by diffing vendor/git2 and vendor/libgit2-sys against the
archives below, and pinned per file in vendor/PINS.toml.

Crates.io archive SHA-256 (Cargo.lock):
- git2 0.22.0: `c497be5cd0f0d090cea6eb2dfc4a241900a884379509ab78d7cca2a30f5b8150`
- libgit2-sys 0.19.0+2.0.0: `0124c60fca92c1c21f68e342143c8f40e8731af94856c6bfde41ef0ee2de0750`

NGG-4311: native HTTP reads `http.sslCAInfo` and `http.sslCAPath` using the
existing proxy URL/path lookup on the full request URL, including the
unqualified fallback. `GIT_SSL_CAINFO` and `GIT_SSL_CAPATH` independently override
their matching configuration keys, including URL-scoped keys. Environment values
are literal paths; configuration values use Git's path expansion. Each OpenSSL
stream receives a new verification store;
no remote configuration changes the process-wide context or a proxy's trust.
An explicit store also disables Apple SecTrust fallback for that stream. Linux
and macOS both build OpenSSL through libgit2-sys/build.rs; macOS additionally
uses SecTrust when no explicit CA locations are configured. Other TLS stream
backends reject explicit CA locations with GIT_ERROR_SSL / GIT_EINVALID.
Missing, unreadable, empty and malformed CA files fail before the handshake.
`http.sslVerify` remains ignored, including false and empty values; certificate
verification stays enabled. git-engine preserves explicit CA configuration
failures as RemoteTransport errors. The transport_tls integration module
creates private trust material at runtime and covers concurrent remotes,
URL overrides, hashed CA directories, wrong trust and invalid files on both
Linux and macOS. Child-process tests cover both CA environment overrides.
The invalid-location test also refuses an untrusted certificate with
`http.sslVerify=false`.

NGG-4311 round b changes
`libgit2-sys/libgit2/src/libgit2/transports/httpclient.c`: `http_client_connect`
passes the full request URL through `server_connect` to trust setup, so path
lookups never use the host-only server URL. Trust setup reads each CA environment
variable before consulting configuration, frees all temporary buffers on error,
and ignores `sslVerify` without changing certificate verification. No private
keys are committed and no dependency was added.
