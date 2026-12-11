# Pinned Git transport dependency fixes

Vendored from the crates.io source archives already pinned by Cargo.lock:
- git2 0.21.0, rust-lang/git2-rs; MIT / Apache-2.0 licenses retained.
- libgit2-sys 0.18.8+1.9.7, libgit2 1.9.7; all bundled licenses retained.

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

The git-engine dependency enables vendored-libgit2 so pkg-config cannot silently
replace these fixes with an unpatched system library. Remove these fixes only
when upstream releases provide equivalent behavior and the transport tests pass.
The delta is audited by diffing vendor/git2 and vendor/libgit2-sys against the
archives below.

Crates.io archive SHA-256 (Cargo.lock):
- git2 0.21.0: `ddddbf932745a6be37109b6112d3ee09696106f848449069d3a57bba937ab82e`
- libgit2-sys 0.18.8+1.9.7: `7f7c568b25d7489bc3fb2988ed69ab111d2944d2f5fec3d5c987fe545ea97b50`
