# Daemon bundles

Run `make build-daemon DAEMON_TARGET=aarch64-unknown-linux-musl` or
`make build-daemon DAEMON_TARGET=x86_64-unknown-linux-musl` on a configured Dagger
engine. The target is required. Builds take the shared gate lock and use separate
per-target caches, release Cargo jobs sized by memory for fat-LTO links, and native Alpine Rust toolchains; the engine
must support the selected platform, using emulation when necessary.

For macOS, run `make build-daemon DAEMON_TARGET=aarch64-apple-darwin` with
`MACOS_SDK` set to a complete macOS SDK directory, or with `xcrun` available.
The Dagger lane cross-compiles the arm64 executable, checks its Mach-O header,
derives the manifest version and protocol from a native build of the same source,
and runs the native Rust bundle verifier. The exported directory is available to
the app's development artifact catalog. The desktop release workflow verifies
and copies it into each macOS app, signs the daemon, refreshes the byte manifest,
then signs the app. The Linux engine cannot execute Mach-O;
run the macOS bootstrap and staging tests on an actual arm64 macOS host before
claiming live execution acceptance.

The exported `dist/daemon-bundles/<target>/` contains exactly `gitvane-daemon` and
`manifest.json`. The producer inspects the copied ELF for the selected architecture,
requires populated load segments, rejects interpreters and shared-library dependencies,
and checks bounded `--probe` output against the source package version. The Rust
verifier independently checks the manifest and bytes. The same binary must execute
`--probe` in clean Alpine 3.23 before export. This demonstrates that runtime only;
it does not promise a minimum kernel or compatibility with every Linux host.

`make build-daemon` builds and packages only; it runs no Cargo tests. The daemon, shared-types and providers-remote tests run in `make verify`, and the musl-only `ssh_owned_process` test runs in its `muslDaemonTests` lane.

`make test-ci` and the full gate include malformed ELF, identity mismatch, mutation,
file-type, size, output-limit and process-lifecycle fixtures. Actual per-platform
builds remain separate explicit commands. A failed export preserves the previous
bundle. Linux bundles are not macOS artifacts or automatic SSH installation.
