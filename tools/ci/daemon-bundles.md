# Daemon bundles

Run `make build-daemon DAEMON_TARGET=aarch64-unknown-linux-musl` or
`make build-daemon DAEMON_TARGET=x86_64-unknown-linux-musl` on a configured Dagger
engine. The source tree must be clean, because the bundle records its commit. The
target is required. Builds take the shared gate lock and use separate
per-host, per-target, per-profile caches. The daemon release profile uses thin LTO.
The builder runs on the engine's native platform. For a different target it uses
Zig to cross-compile Rust and C dependencies, including vendored OpenSSL and zlib.
Only bundle validation and the runtime `--probe` execute on the target platform.

`make build-daemon` runs this target for the host's own daemon target:
`x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl` or `aarch64-apple-darwin`
(macOS arm64). An explicit `DAEMON_TARGET` overrides it. NGG-2209.

For macOS, run `make build-daemon DAEMON_TARGET=aarch64-apple-darwin` with
`MACOS_SDK` set to a complete macOS SDK directory, or with `xcrun` available.
The Dagger lane cross-compiles the arm64 executable, checks its Mach-O header,
derives the manifest version and protocol from a native build of the same source,
and runs the native Rust bundle verifier. The exported directory is available to
the app's development artifact catalog. The macOS app package copies it,
with both Linux musl bundles, into `Contents/Resources/daemon-bundles/`. Signing
deep-signs the app, refreshes the macOS daemon manifest with
`daemon_bundle.py --refresh-signed-macos`, verifies it with `--verify-macos`, then
applies a shallow final seal. The validator checks every bundle's file set and
re-verifies the macOS manifest digest. The Linux engine cannot execute Mach-O;
run the macOS bootstrap and staging tests on an actual arm64 macOS host before
claiming live execution acceptance.

The exported `dist/daemon-bundles/<target>/` contains exactly `gitvane-daemon` and
`manifest.json`. The producer inspects the copied ELF for the selected architecture,
requires populated load segments, rejects interpreters and shared-library dependencies,
and checks bounded `--probe` output against the source package version. The Rust
verifier independently checks the manifest and bytes. The same binary must execute
`--probe` in clean Alpine 3.23 before export. This demonstrates that runtime only;
it does not promise a minimum kernel or compatibility with every Linux host.

`make build-daemon` builds and packages only; it runs no Cargo tests. `make verify` runs the daemon tests on the engine-native musl target through `muslDaemonTests`, while the gnu-target daemon tests run in the `rust` workspace lane; `daemonLifecycleTests` (`make test-daemon-lifecycle`) is a standalone lane that is not in `VERIFY_LANE_NAMES`. The musl lane (linux/arm64 maps to aarch64-unknown-linux-musl, linux/amd64 to x86_64-unknown-linux-musl; any other engine platform is refused) selects `MUSL_DAEMON_TESTS` (`probe`, `process`, `dependency_boundary`, `prepare_bootstrap`, `owned_process`, `ssh_owned_process`) and fails unless every test that `tools/ci/repin.py` declares for that target ran, including `prepare_bootstrap::supported`. It then runs `daemon_artifact` for `shared-types` and `providers-remote`. These tests use the test profile. The macOS arm64 `supported` tests are only compile-checked by the `macosClippy` lane; no Dagger lane executes them.

`make test-ci` and the full gate include malformed ELF, identity mismatch, mutation,
file-type, size, output-limit and process-lifecycle fixtures. Actual per-platform
builds remain separate explicit commands. A failed export preserves the previous
bundle. Linux bundles are not macOS artifacts or automatic SSH installation.
