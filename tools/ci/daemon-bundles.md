# Linux daemon bundles

Run `make daemon-bundle DAEMON_TARGET=aarch64-unknown-linux-musl` or
`make daemon-bundle DAEMON_TARGET=x86_64-unknown-linux-musl` on a configured Dagger
engine. The target is required. Builds take the shared gate lock and use separate
per-target caches, one Cargo job, and native Alpine Rust toolchains; the engine
must support the selected platform, using emulation when necessary.

The exported `dist/daemon-bundles/<target>/` contains exactly `gitvane-daemon` and
`manifest.json`. The producer inspects the copied ELF for the selected architecture,
requires populated load segments, rejects interpreters and shared-library dependencies,
and checks bounded `--probe` output against the source package version. The Rust
verifier independently checks the manifest and bytes. The same binary must execute
`--probe` in clean Alpine 3.23 before export. This demonstrates that runtime only;
it does not promise a minimum kernel or compatibility with every Linux host.

`make test-ci` and the full gate include malformed ELF, identity mismatch, mutation,
file-type, size, output-limit and process-lifecycle fixtures. Actual per-platform
builds remain separate explicit commands. A failed export preserves the previous
bundle. Linux bundles are not macOS artifacts, assembled Tauri resources, signed
releases, or automatic SSH installation; those remain separate prerequisites.
