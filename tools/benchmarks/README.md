# Native benchmarks

## Remote Tailscale latency

On a Linux client joined to the tailnet, configure the live SSH fixture variables
listed in `crates/providers/remote/tests/live_remote.rs`. Point
`GITVANE_LIVE_SSH_HOST` at the Tailscale peer and use a release daemon bundle.
Build the ignored `live_remote` test binary through the remote Dagger engine with
`make remote-live-testbin REMOTE_LIVE_TEST=live_remote`, then run
`tools/benchmarks/remote-tailscale-latency <exported-test-binary>`.
The runner checks `tailscale ping`, takes 100 commit graph and 100 status RPC
samples on an authenticated session, and requires each operation to measure
p50 below 50 ms and p99 below 200 ms. Record the peer, client, commit, daemon
build, and complete command output when claiming acceptance. Loopback VM
figures do not establish the Tailscale budget.

## MicroVM lifecycle measurement

The dev-only harness is `tools/benchmarks/microvm/harness.rs`. The KVM-free
contract tests run under `measurement::` in `agents_integration`.
Run the KVM-free tests with `"$MICROVM_TEST_BIN" measurement::` after selecting
the exported binary. The live
runner executes the ignored native tests listed in `LIVE_TESTS` from the
`agents_integration` binary. On x86_64 Linux, export it with
`make microvm-measurement-testbin` to `dist/microvm/agents_integration`. On
Apple Silicon, `make microvm-measurement-macos-testbin` exports
`dist/microvm/agents_integration-macos-arm64`; sign it with
`tools/macos-dev-codesign-runner.sh --sign-only dist/microvm/agents_integration-macos-arm64` before running it. Set
`MICROVM_TEST_BIN` to the appropriate binary and run it manually on that host.
Stage the manifest, kernel, base rootfs, both layers and Claude Code's program together in a fresh directory. Set each
file to mode `0444` and the staging directory to a non-writable mode such as `0555`.
The original `dist/` files have mode `0644` and cannot be used directly: the
scratch overlay rejects a base image with any write bit. Do not change `dist/`.

```sh
SOURCE=/absolute/path/to/dist/guest-images/native/base
STAGE=$(mktemp -d /absolute/path/to/staging-parent/ngg-microvm.XXXXXX)
for file in manifest.json kernel rootfs.squashfs; do
  cp "$SOURCE/$file" "$STAGE/$file"
  chmod 0444 "$STAGE/$file"
done
cp "$SOURCE/../layers/codex/layer.squashfs" "$STAGE/codex.squashfs"
chmod 0444 "$STAGE/codex.squashfs"
cp "$SOURCE/../layers/claude-code/layer.squashfs" "$STAGE/claude.squashfs"
curl -fsSL "$CLAUDE_PROGRAM_URL" -o "$STAGE/claude"
echo "$CLAUDE_PROGRAM_SHA256  $STAGE/claude" | sha256sum -c -
truncate -s %512 "$STAGE/claude"
chmod 0444 "$STAGE/claude.squashfs" "$STAGE/claude"
chmod 0555 "$STAGE"
```

`CLAUDE_PROGRAM_URL` and `CLAUDE_PROGRAM_SHA256` are the pin of this architecture in
`crates/shared-types/src/host_program.rs`. The runner checks paths, file and
directory modes, and all six SHA-256 values
before launching the test binary. The lifecycle sample runs `/bin/sh` from the base
image to produce its first byte; it does not require a CLI profile or optional
agent layer. Session tests mount the Codex layer. One needs no
account. The last entry of `LIVE_TESTS` runs `codex exec` against the real model and
fails without `NGG_MICROVM_CODEX_AUTH_FILE` and `NGG_MICROVM_CODEX_MODEL`. It works on
a temporary copy of the login. A token refresh rotates only that copy, so use a
dedicated login and delete it from the host after the run.

```sh
sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
export NGG_MICROVM_BENCH_RUN=host-run-01
export NGG_MICROVM_BENCH_MANIFEST="$STAGE/manifest.json"
export NGG_MICROVM_BENCH_MANIFEST_SHA256="$(sha "$STAGE/manifest.json")"
export NGG_MICROVM_BENCH_KERNEL="$STAGE/kernel"
export NGG_MICROVM_BENCH_KERNEL_SHA256="$(sha "$STAGE/kernel")"
export NGG_MICROVM_BENCH_ROOTFS="$STAGE/rootfs.squashfs"
export NGG_MICROVM_BENCH_ROOTFS_SHA256="$(sha "$STAGE/rootfs.squashfs")"
export NGG_MICROVM_BENCH_CODEX_LAYER="$STAGE/codex.squashfs"
export NGG_MICROVM_BENCH_CODEX_LAYER_SHA256="$(sha "$STAGE/codex.squashfs")"
export NGG_MICROVM_BENCH_CLAUDE_LAYER="$STAGE/claude.squashfs"
export NGG_MICROVM_BENCH_CLAUDE_LAYER_SHA256="$(sha "$STAGE/claude.squashfs")"
export NGG_MICROVM_BENCH_CLAUDE_PROGRAM="$STAGE/claude"
export NGG_MICROVM_BENCH_CLAUDE_PROGRAM_SHA256="$(sha "$STAGE/claude")"
export MICROVM_TEST_BIN=/absolute/path/to/agents_integration
export GITVANE_MICROVM_SCRATCH_ROOT=/absolute/path/to/private-scratch
export NGG_MICROVM_REAL_REPOSITORY=/absolute/path/to/disposable-repository
export NGG_MICROVM_BENCH_KEEP_DIR=/absolute/path/to/console-and-fixture-output
python3 tools/benchmarks/microvm/run_live_tests.py
```

| Variable | Value |
|---|---|
| `MICROVM_TEST_BIN` | Absolute executable path to the signed native integration binary. |
| `GITVANE_MICROVM_SCRATCH_ROOT` | Existing directory owned by the current user, mode `0700`; on macOS it must be on an external volume. |
| `NGG_MICROVM_REAL_REPOSITORY` | Existing real repository directory with a `.git` entry for the live share fixture. |
| `NGG_MICROVM_BENCH_RUN` | Unique nonempty record label containing letters, digits, and hyphens. |
| `NGG_MICROVM_BENCH_MANIFEST` | Absolute path to the staged `0444` manifest. |
| `NGG_MICROVM_BENCH_MANIFEST_SHA256` | Lowercase SHA-256 of the raw staged manifest bytes. |
| `NGG_MICROVM_BENCH_KERNEL` | Absolute path to the staged `0444` kernel. |
| `NGG_MICROVM_BENCH_KERNEL_SHA256` | Lowercase SHA-256 of the staged kernel. |
| `NGG_MICROVM_BENCH_ROOTFS` | Absolute path to the staged `0444` rootfs SquashFS. |
| `NGG_MICROVM_BENCH_ROOTFS_SHA256` | Lowercase SHA-256 of the staged rootfs. |
| `NGG_MICROVM_BENCH_CODEX_LAYER` | Absolute path to the staged `0444` Codex layer SquashFS. |
| `NGG_MICROVM_BENCH_CODEX_LAYER_SHA256` | Lowercase SHA-256 of the staged Codex layer. |
| `NGG_MICROVM_BENCH_CLAUDE_LAYER`, `..._SHA256` | Staged `0444` launcher layer and its digest. |
| `NGG_MICROVM_BENCH_CLAUDE_PROGRAM`, `..._SHA256` | Staged `0444` program padded to 512 bytes, and its digest. |
| `NGG_MICROVM_CODEX_AUTH_FILE` | Absolute path to the `auth.json` of a dedicated Codex login. |
| `NGG_MICROVM_CODEX_MODEL` | Model identifier for the `codex exec` run. |
| `NGG_MICROVM_BENCH_SIDECAR_DIR` | Linux only: absolute, root-owned sidecar bundle directory. |
| `NGG_MICROVM_BENCH_SIDECAR_SHA256` | Linux only: lowercase sidecar manifest digest. |
| `NGG_MICROVM_BENCH_KEEP_DIR` | Optional absolute directory for cycle fixtures and guest console tails, including on failure. |

### Only the Claude Code launcher, on x86_64 Linux with KVM

Takes the repacked image of `make guest-image-repack` (or a `make guest-image` build)
and needs no account.
Set `CLAUDE_PROGRAM_SHA256` to the x86_64 pin of `crates/shared-types/src/host_program.rs`. It checks the launcher, the published program against the
image's glibc, the read of `/dev/vdi` and the start from the scratch disk.

```sh
make microvm-measurement-testbin TESTBIN_ARCH=x86_64
make sidecars SIDECAR_ARCH=x86_64-linux
STAGE=$(mktemp -d) && LAYOUT=dist/guest-repack/layout
oras pull --oci-layout "$LAYOUT:x86_64-linux-base" -o "$STAGE"
oras pull --oci-layout "$LAYOUT:x86_64-linux-claude-code" -o "$STAGE/launcher"
mv "$STAGE/launcher/layer.squashfs" "$STAGE/claude.squashfs" && rm -r "$STAGE/launcher"
curl -fsSL https://downloads.claude.ai/claude-code-releases/2.1.286/linux-x64/claude -o "$STAGE/claude"
echo "$CLAUDE_PROGRAM_SHA256  $STAGE/claude" | sha256sum -c -
truncate -s %512 "$STAGE/claude"
chmod 0444 "$STAGE/manifest.json" "$STAGE/kernel" "$STAGE/rootfs.squashfs" "$STAGE/claude.squashfs" "$STAGE/claude"
chmod 0555 "$STAGE"
sha() { sha256sum "$1" | cut -d' ' -f1; }
for pair in MANIFEST:manifest.json KERNEL:kernel ROOTFS:rootfs.squashfs CLAUDE_LAYER:claude.squashfs CLAUDE_PROGRAM:claude; do
  export "NGG_MICROVM_BENCH_${pair%%:*}=$STAGE/${pair#*:}" "NGG_MICROVM_BENCH_${pair%%:*}_SHA256=$(sha "$STAGE/${pair#*:}")"
done
export GITVANE_MICROVM_SCRATCH_ROOT=$(mktemp -d)
sudo cp -r dist/sidecars/x86_64-linux /opt/gitvane-sidecars
export NGG_MICROVM_BENCH_SIDECAR_DIR=/opt/gitvane-sidecars
export NGG_MICROVM_BENCH_SIDECAR_SHA256=$(sha "$NGG_MICROVM_BENCH_SIDECAR_DIR/manifest.json")
dist/microvm/agents_integration session::live_guest_claude_layer_runs_the_downloaded_program --exact --ignored --nocapture
```

`NGG_MICROVM_BENCH_PROFILE` is no longer read by the lifecycle test. Remove it
from older run scripts; the test no longer installs a credential payload.

On Linux, also set `NGG_MICROVM_BENCH_SIDECAR_DIR` and
`NGG_MICROVM_BENCH_SIDECAR_SHA256` to the absolute bundle directory and its
manifest digest. Run from the repository root. The runner writes
`dist/microvm/records/<run>.json` only after all requested cycles finish
with clean teardown. It refuses before starting a cycle when KVM or the macOS
virtualization entitlement is unavailable. A guest that never emits stdout or
stderr fails the run rather than receiving a fabricated first-output time. The
runner then executes `/bin/true` through the guest task protocol and requires a
zero exit event. A separate guest Python task writes, syncs and reads 1 MiB
through `/worktree`; the host checks the bytes, mode and mtime through git-engine.
Each cycle uses a private payload directory that the host removes after stop.
The guest creates the payload exclusively and reads with `O_DIRECT`; Linux
virtiofsd honors that flag through `--allow-direct-io`. A failed direct read
rejects the sample.
The record includes the guest monotonic write/read boundaries, byte count,
and separate VirtioFS write/read bytes per second. A missing exit, incomplete
sample, failed host check or timeout rejects the whole record. The manual
fixture uses SQL session records and an inert gateway capability;
its timings cover the real VM backend and guest transport, not provider egress.

Each cycle starts a new session against the same immutable guest artifacts.
`preflight_ns` starts at the public session call and ends when the backend
launch begins; `boot_to_handshake_ns` ends when the guest handshake returns;
`spawn_ns` ends when the public session start call returns; `first_output_ns`
ends when a one-byte guest task completes and its stdout is
received; `stop_ns`
starts at the public stop call and ends when the backend stop returns; and
`teardown_ns` ends when the public stop returns its complete report. The first
cycle is labeled `first in-process cycle`; later cycles are warm with respect
to host caches. Neither label proves an OS-cold boot. Per-cycle resource
snapshots before launch, at handshake and after teardown record session-scoped
Linux VMM and virtiofsd PIDs, macOS in-process VM activity, fixture mounts,
sockets, scratch directories and files, and the host process peak RSS. A new
resource or a still-active macOS VM after teardown
rejects the record. `first_output_bytes_per_second` is a one-byte task output
sample, not sustained guest or VirtioFS throughput. The handshake resource
probe runs before the task, so first-output
 latency and its bytes/s sample include probe time. Start percentiles stop at
 the handshake mark and exclude that probe.

On macOS, each cycle's `boot_trace` timestamps typed events in nanoseconds from
the entry to `VzActor::start`. It includes template and session VZ calls,
restore and fallback decisions, the first console byte for each VM, guest init
and runtime stages, task start and listening, vsock attempts, and verified
handshake acceptance. Console events are stamped when the host receives each
complete line; they are not guest clock readings. The trace stores at most 2048
events and sets `truncated` if that limit is reached. It never stores console
text. Other backends record `boot_trace: null`.
If a macOS launch fails after tracing begins, `<run>.failure.json` records
`status: failed`, the typed `restore_failure`, and the boot trace. It does not
contain start percentiles or count as an accepted measurement.
If all cycles complete but warm restore acceptance fails, the same failure
artifact contains the rejected measurement and its per-cycle traces and typed
restore failure. It does not count as an accepted measurement.

Preserve the test binary's
build revision, signing mode, artifact provenance, host load and full command
beside any accepted record. `first_cycle_start_ns` and
`subsequent_start` retain the chronological preflight-to-handshake summaries.
`spawn` reports p50/p95/max across public session start calls.
`cold_start` includes cold boots and cold fallbacks; `warm_start` includes only
successful restores. Both report p50/p95/max and their sample counts, so an
absent restore population remains `null` on Linux. On macOS, an accepted record
requires every repeat cycle to report a successful restore callback and a
restored start; a cold fallback rejects the run. `teardown` reports p50/p95/max
from stop request through cleanup. Host RAM, signing mode, scratch filesystem,
manifest, kernel, rootfs and sidecar SHA-256 digests, artifact sizes and
repetitions accompany the per-cycle evidence. Report misses against the plan's
200 ms target without changing the data. Match artifact digests and source
revision before comparing records.

## GPUI dashboard cold start

`tools/benchmarks/gpui_cold_start.sh <binary> <data-dir> <runs> <csv>` launches the
`gitvane-gpui` release binary with `GITVANE_DATA_DIR=<data-dir>`. For each run it waits
for `gitvane::startup` `first_dashboard_frame_with_rows` in `<data-dir>/gitvane.log`,
records `elapsed_ms` and the wall time from spawn, then kills the process.

The event fires once every local recent has left Loading. Its clock starts in `main()`,
so `elapsed_ms` excludes exec and dyld time, while `wall_ms` includes them plus up to
20 ms of polling. The fixture must hold `release`-profile recents: with none, the event
never fires.
