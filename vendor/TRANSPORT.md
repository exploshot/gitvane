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

NGG-4351: `apply.c` applies the hunks of a removal too, so a deletion needs the
whole working file to match, and applying to the working directory refuses to
overwrite an ignored file or a file that stands where a directory is needed.

The git-engine dependency enables vendored-libgit2 so pkg-config cannot silently
replace these fixes with an unpatched system library. Remove these fixes only
when upstream releases provide equivalent behavior and the transport tests pass.
The delta is audited by diffing vendor/git2 and vendor/libgit2-sys against the
archives below, and pinned per file in vendor/PINS.toml.

Crates.io archive SHA-256 (Cargo.lock):
- git2 0.22.0: `c497be5cd0f0d090cea6eb2dfc4a241900a884379509ab78d7cca2a30f5b8150`
- libgit2-sys 0.19.0+2.0.0: `0124c60fca92c1c21f68e342143c8f40e8731af94856c6bfde41ef0ee2de0750`

NGG-4311: native HTTP reads `http.sslCAInfo` and `http.sslCAPath` using the
existing proxy URL/path lookup on the request URL without its query, including the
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
failures as scrubbed Git errors with the selected source. The transport_tls integration module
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

NGG-4311 round c report

`httpclient.c` gives trust lookup a shallow view of the request URL with a null
query. `git_remote__http_config` duplicates that view before trimming its path;
the request and repository path remain intact. The client's server URL cannot
replace this view: `server_setup_from_url` retains only scheme, host and port.
The helper optionally returns the exact successful config key. Trust setup
records either that key or the overriding environment variable, and TLS location
errors name the selected sources. With both locations configured, both sources
are named because OpenSSL loads them together. `remote_guard.rs` preserves the
scrubbed diagnostic in `Error::Git` instead of replacing it with a fixed
`RemoteTransport` reason. Allocation errors retain their original diagnostics.

Manual lookup trace (not execution evidence)

In the sequences below, P is exactly `server.port` for the relevant fixture
(Q is `other_server.port`). These ephemeral ports cannot be given numeric values
without running the tests. K is substituted literally with `sslCAInfo` or
`sslCAPath`; stop at the first key present. These are config lookup spellings,
including the case supplied to `git_remote__http_config`.

For remote `https://localhost:P/repo.git`, the first GET is
`/repo.git/info/refs?service=git-upload-pack`. The shallow view removes its query.
`git_remote__http_config` duplicates it, `url_config_trim` produces the paths
shown here, and `git_net_url_fmt` emits these exact keys in order:

1. `http.https://localhost:P/repo.git/info/refs.K`
2. `http.https://localhost:P/repo.git/info/.K`
3. `http.https://localhost:P/repo.git/info.K`
4. `http.https://localhost:P/repo.git/.K`
5. `http.https://localhost:P/repo.git.K`
6. `http.https://localhost:P/.K`
7. `http.https://localhost:P.K`
8. `http.K` (unqualified fallback)

Call this sequence A(P,K). A(Q,K) has exactly the same spellings with Q.
For remote `https://localhost:P/repo.git-other`, the exact sequence B(P,K) is:

1. `http.https://localhost:P/repo.git-other/info/refs.K`
2. `http.https://localhost:P/repo.git-other/info/.K`
3. `http.https://localhost:P/repo.git-other/info.K`
4. `http.https://localhost:P/repo.git-other/.K`
5. `http.https://localhost:P/repo.git-other.K`
6. `http.https://localhost:P/.K`
7. `http.https://localhost:P.K`
8. `http.K`

B never tries `http.https://localhost:P/repo.git.K`. For the invalid-location
fixture at `https://localhost:1/repo.git`, A(1,K) is the same eight exact keys
with the literal port `1`.

`per_remote_ca_locations_preserve_verification` removes both CA environment
variables in an isolated child. Each row traces both helper invocations;
"all" means all eight keys, including the absent unqualified fallback.

| Case in execution order | sslCAInfo keys tried | sslCAPath keys tried | Expected result |
| --- | --- | --- | --- |
| No configured trust | A(P,sslCAInfo), all | A(P,sslCAPath), all | Certificate refused |
| Correct unqualified file | A(P,sslCAInfo), all | A(P,sslCAPath), all | Accepted |
| Wrong unqualified file | A(P,sslCAInfo), all | A(P,sslCAPath), all | Certificate refused |
| Correct scoped file, wrong fallback | A(P,sslCAInfo), 1–5 | A(P,sslCAPath), all | Accepted |
| Sibling, wrong fallback, correct repo.git key | B(P,sslCAInfo), all | B(P,sslCAPath), all | Certificate refused |
| Sibling, correct fallback, wrong repo.git key | B(P,sslCAInfo), all | B(P,sslCAPath), all | Accepted |
| Scoped hashed directory, empty fallback directory | A(P,sslCAInfo), all | A(P,sslCAPath), 1–5 | Accepted |
| Primary concurrent fetch, three times | A(P,sslCAInfo), all | A(P,sslCAPath), all | Accepted |
| Secondary concurrent fetch, three times | A(Q,sslCAInfo), all | A(Q,sslCAPath), all | Accepted |
| Primary trust removed | A(P,sslCAInfo), all | A(P,sslCAPath), all | Certificate refused |
| Primary wrong trust restored | A(P,sslCAInfo), all | A(P,sslCAPath), all | Certificate refused |

Expected primary population: twelve TLS connections, seven requests. Secondary:
three connections and three requests. The request assertion checks the discovery
query is still sent on the wire. With `lookup_url.query = NULL` removed, every
URL-scoped spelling in A gains `?service=git-upload-pack` immediately before
`.K`; the wrong unqualified file is selected in the scoped-file case, so its
successful-fetch assertion fails. The scoped-directory case likewise selects
its empty unqualified directory. This is a manual counterfactual, not a run.

`invalid_ca_locations_are_explicit_errors` traces the missing file, symlink loop,
empty file, malformed file and directory-as-file cases twice, once per key:

| Config source | sslCAInfo keys tried | sslCAPath keys tried | Expected diagnostic |
| --- | --- | --- | --- |
| `http.sslCAInfo`, five cases | A(1,sslCAInfo), all | A(1,sslCAPath), all | Names `http.sslCAInfo` |
| `http.https://localhost:1/repo.git.sslCAInfo`, five cases | A(1,sslCAInfo), 1–5 | A(1,sslCAPath), all | Names the exact scoped key |
| Empty unqualified value | A(1,sslCAInfo), all | A(1,sslCAPath), all | SSL location error |
| sslVerify=false, no trust | A(P,sslCAInfo), all | A(P,sslCAPath), all | Certificate refused |

The first ten cases check both native and GitVane errors, so each row's lookup
sequence runs twice per case. The empty-value case runs once. None reaches a
socket until the final certificate-refusal case.

`ca_environment_overrides_config` traces six isolated child scenarios:

| Environment source | Mode | sslCAInfo keys tried | sslCAPath keys tried | Expected result |
| --- | --- | --- | --- | --- |
| GIT_SSL_CAINFO | trusted file, wrong scoped config | None | A(P,sslCAPath), all | Accepted |
| GIT_SSL_CAINFO | wrong file, correct scoped config | None | A(P,sslCAPath), all | Certificate refused |
| GIT_SSL_CAINFO | missing file, correct scoped config | None | A(P,sslCAPath), all | Names GIT_SSL_CAINFO |
| GIT_SSL_CAPATH | trusted directory, wrong scoped config | A(P,sslCAInfo), all | None | Accepted |
| GIT_SSL_CAPATH | empty directory, correct scoped config | A(P,sslCAInfo), all | None | Certificate refused |
| GIT_SSL_CAPATH | empty path string, correct scoped config | A(P,sslCAInfo), all | None | Names GIT_SSL_CAPATH |

Environment selection bypasses `git_remote__http_config`, `url_config_trim` and
`git_net_url_fmt` for that location completely. Invalid environment cases check
both native and GitVane errors and therefore repeat their lookup sequence twice;
no connection is made. Expected totals: six cases, four connections, two requests.
The other location has no configured key in these isolated fixtures.

The unchanged `trusted_tls_transport_regressions` uses process-wide trust rather
than these keys. Its initial localhost discovery requests follow A(P,K), all
keys absent for both K values; every new connection repeats that sequence.
Redirects are refused before connecting to their targets. Receive-pack discovery
has the same path and a `git-receive-pack` query, removed identically for lookup.
Its POST uses the following exact keys for each K, again all absent:

1. `http.https://localhost:P/repo.git/git-receive-pack.K`
2. `http.https://localhost:P/repo.git/.K`
3. `http.https://localhost:P/repo.git.K`
4. `http.https://localhost:P/.K`
5. `http.https://localhost:P.K`
6. `http.K`

Validation: rustfmt applied to both touched Rust files; no compilation, test,
macOS lane or gate run. Test names are unchanged, so lane populations and name
digests are unchanged. Vendored file hashes in PINS.toml were regenerated.
Static checks: 20/20 libgit2-sys patched hashes match PINS.toml, four TLS
test functions remain, and all four helper declaration/definition/call sites
use the new signature. `git diff --check` passes. These are source checks, not
compiled evidence. The child regression also requires libtest to report exactly
one passing test, so a filter miss cannot pass silently.
No git writes, tracker calls or scratch files were made.

NGG-4310: `git_remote_http_proxy_config` returns the URL-scoped proxy setting
without the environment fallback. `git_remote_fetch_with_checkpoint` runs a fetch
with a thread-scoped checkpoint that is polled during DNS lookup, connect, read
and write on the built-in POSIX socket stream; a negative result cancels the
fetch. An abandoned DNS lookup finishes on a detached thread and frees its own
state. While a checkpoint is set, `GIT_SSL_CAINFO` and `GIT_SSL_CAPATH` are
ignored and raw HTTP requests and responses are not traced. The socket read and
write wait now requires EAGAIN or EWOULDBLOCK instead of any other error.

NGG-4310 round b: checkpoint socket waits retry EINTR without resetting their
timeout accounting. Cancellation stops address iteration, retains the cancellation
diagnostic during DNS lookup. The second nonblocking setup is skipped for
checkpoint fetches; other fetches close the socket and free addresses if it fails. Subtree extra headers follow config order,
skipping matches worse than the best path length and then username match. Empty
selected values reset the header list. Rust rejects malformed and libgit2-reserved
headers before fetching, preserves transport diagnostics and removes selected
header values, their tokens and URL userinfo from fetch error text. Tests cover
CONNECT header isolation, a fresh child TMPDIR scan and POSIX DNS cancellation
with a controlled getaddrinfo interposition. Builds and Rust tests are deferred
to the orchestrator; round b updated the socket.c hash in PINS.toml.
