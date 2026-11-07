# Phase 2 native benchmarks (NGG-37)

## Remote Tailscale latency (NGG-264)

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

Generate disposable fixtures outside the checkout; the destination must not exist:

```sh
python3 tools/benchmarks/create_phase2_fixtures.py /absolute/path/to/new-fixtures
```

`fixture.json` records the Git version, object counts and heads. Fixtures contain
100,001 commits each: one linear history, one with 5,000 merge commits, and three
linked worktrees plus their main worktree. Generation uses Git fast-import.

Start the authorized development application with `pnpm dev:mcp`. Connect the
pinned development MCP client as described in `tools/tauri-mcp/README.md`, focus
the native window, and execute this in its webview:

```js
await eval(await (await fetch('/tools/benchmarks/native_phase2.js')).text())
```

Call `window.gitvaneBenchmark.open(path)`, then `loadAll()`, then `scroll()`.
Long calls should run as a background promise whose result is polled separately;
the MCP transport timeout can expire before the operation finishes. Read
`window.gitvaneBenchmark.results` to export the observations. `loadAll()` accepts
an explicitly truncated snapshot and records that fact. It never claims that a
bounded snapshot represents every commit in a larger repository.

Keep the window focused: background requestAnimationFrame throttling invalidates
frame measurements. Source changes may restart the development app or reload its
webview. Record the commit, dirty state, viewport, pixel ratio and concurrent load.

The default scrolling sample advances across the entire loaded graph over 300 animation
frames, reporting 299 frame intervals and the number of mounted rows. For a matched
continuous-scroll sample over a many-ref repository's initial window, run
`scroll(90, 14, 5000)` three times: 89 intervals per run, starting at 1,000px and
advancing 14px per frame. The explicit minimum checks the actual loaded population.
Each result records per-frame focus and visibility; discard runs that lose either. These are
observed frame intervals, not isolated renderer CPU timings. `open()` includes two
settling frames. Reopening an existing tab measures a warm tab switch, not a fresh
Git traversal. Use a fresh process to measure cold application/cache behavior.

## Development observations, 2026-09-06

Worktree: `codex/dashboard-workspace`, based on `4209f0a`, with uncommitted Phase 2
changes. Native debug build on macOS 26.4 (25E246), Mac13,1, 10 CPU cores, 32 GiB
RAM, external SSD, Git 2.54.0. Viewport 1280 × 800, device pixel ratio 2. Remote
verification and other desktop work were active; these are exploratory samples,
not a release-build performance gate.

| Fixture | Initial 5,000 rows | Load complete 100,001 snapshot | Frame p50 / p95 / p99 | Maximum |
|---|---:|---:|---:|---:|
| Linear | 259 ms | 12,132 ms, 34 page requests | 17 / 19 / 25 ms | 31 ms |
| 5,000 merges | 337 ms | 12,400 ms, 34 page requests | 17 / 18 / 21 ms | 30 ms |

Both samples mounted 28 commit rows. Of 299 intervals, 170 linear and 180 merge
intervals exceeded 16.67 ms. The strict 60fps frame budget was **not met** in these
samples. Millisecond clock quantization also affects threshold counts; do not
reinterpret a measured 17 ms interval as a precise sub-millisecond CPU cost.

First opens of the three linked worktrees took 292, 366 and 333 ms. Twelve warm
switches were approximately 50 ms each, meeting the sub-second warm-switch target
for this fixture. This does not establish a cold-start, memory or cache-growth
budget. Those measurements and repeated release-build samples remain outstanding.

Raw local observations are retained in the ignored
`qa/output/phase2-synthetic-benchmark.json`. The generation and measurement scripts
are versioned so results can be reproduced without that local file.

The available nixpkgs checkout contains 1,184,333 reachable commits and 409,424
merges at `46abe38280990baa90ccd63b1df62b78c258f3ad`. It is a read-only stress
fixture. Initial 5,000-row observations ranged from 3,024 ms to 4,494 ms across
uncontrolled development runs. Its native watcher plan exceeds the directory
budget and visibly falls back to periodic reconciliation. The graph snapshot
budget remains 200,000 commits, not the full million-commit repository.

A later nixpkgs snapshot load exceeded the 45-second harness timeout. No full
snapshot-load timing or million-commit rendering result is claimed. A sampled
native process RSS during that run was approximately 1,038 MiB; this is neither a
peak nor an isolated graph-memory measurement and includes the rest of the app.

## Indexed history scale probe (NGG-284)

Open the authorized native development app with a repository containing at least 1,000,000 indexed
commits. Load the probe in its focused webview:

```js
await eval(await (await fetch('/tools/benchmarks/indexed_history_scale.js')).text())
await window.gitvaneScaleBenchmark.open('/absolute/path/to/repository', 'debug')
await window.gitvaneScaleBenchmark.seek('/absolute/path/to/repository')
window.gitvaneScaleBenchmark.results
```

Pass the actual build profile to `open`. It waits for the durable index to finish,
checks the runtime commit population, then measures a 90%-depth seek from scroll
dispatch to a hydrated commit row. The seek fails above 500 ms or if the mounted
row count exceeds the fixed-row viewport bound. Keep the native window focused
and record the build SHA and fixture with the returned result. This Vite-loaded
probe does not establish a release-build result, indexing time, or remote push
delivery.

## MicroVM lifecycle measurement (NGG-76)

The dev-only harness is `tools/benchmarks/microvm/harness.rs`. The KVM-free
contract tests run under `measurement::` in `agents_integration`;
`session::measured_cycle_uses_public_session_with_fake_services`
checks the real `MicroVmSession` API with fake backend, records, gateway and transport.
Run the KVM-free tests with `agents_integration measurement::`. The live
runner executes the five ignored native session tests in the `agents_integration`
binary. On x86_64 Linux, the orchestrator exports it with
`make microvm-measurement-testbin` to `dist/microvm/agents_integration`. On
Apple Silicon, `make microvm-measurement-macos-testbin` exports
`dist/microvm/agents_integration-macos-arm64`; sign it with
`tools/macos-dev-codesign-runner.sh --sign-only` before running it. Set
`MICROVM_TEST_BIN` to the appropriate binary and run it manually on that host.
Stage the manifest, kernel, and base rootfs together in a fresh directory. Set each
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
chmod 0555 "$STAGE"
```

The runner checks paths, file and directory modes, and all three SHA-256 values
before launching the test binary. The lifecycle sample runs `/bin/sh` from the base
image to produce its first byte; it does not require a CLI profile or optional
agent layer. The other probes use `/bin/python3` from the base image. An absent
Codex layer is therefore unrelated to this acceptance run.

```sh
sha() { shasum -a 256 "$1" | cut -d' ' -f1; }
export NGG_MICROVM_BENCH_RUN=host-run-01
export NGG_MICROVM_BENCH_MANIFEST="$STAGE/manifest.json"
export NGG_MICROVM_BENCH_MANIFEST_SHA256="$(sha "$STAGE/manifest.json")"
export NGG_MICROVM_BENCH_KERNEL="$STAGE/kernel"
export NGG_MICROVM_BENCH_KERNEL_SHA256="$(sha "$STAGE/kernel")"
export NGG_MICROVM_BENCH_ROOTFS="$STAGE/rootfs.squashfs"
export NGG_MICROVM_BENCH_ROOTFS_SHA256="$(sha "$STAGE/rootfs.squashfs")"
export MICROVM_TEST_BIN=/absolute/path/to/agents_integration
export NGG_MICROVM_BENCH_KEEP_DIR=/absolute/path/to/console-and-fixture-output
python3 tools/benchmarks/microvm/run_live_tests.py
```

| Variable | Value |
|---|---|
| `MICROVM_TEST_BIN` | Absolute executable path to the signed native integration binary. |
| `NGG_MICROVM_BENCH_RUN` | Unique nonempty record label containing letters, digits, and hyphens. |
| `NGG_MICROVM_BENCH_MANIFEST` | Absolute path to the staged `0444` manifest. |
| `NGG_MICROVM_BENCH_MANIFEST_SHA256` | Lowercase SHA-256 of the raw staged manifest bytes. |
| `NGG_MICROVM_BENCH_KERNEL` | Absolute path to the staged `0444` kernel. |
| `NGG_MICROVM_BENCH_KERNEL_SHA256` | Lowercase SHA-256 of the staged kernel. |
| `NGG_MICROVM_BENCH_ROOTFS` | Absolute path to the staged `0444` rootfs SquashFS. |
| `NGG_MICROVM_BENCH_ROOTFS_SHA256` | Lowercase SHA-256 of the staged rootfs. |
| `NGG_MICROVM_BENCH_SIDECAR_DIR` | Linux only: absolute sidecar bundle directory. |
| `NGG_MICROVM_BENCH_SIDECAR_SHA256` | Linux only: lowercase sidecar manifest digest. |
| `NGG_MICROVM_BENCH_KEEP_DIR` | Optional absolute directory for cycle fixtures and guest console tails, including on failure. |

`NGG_MICROVM_BENCH_PROFILE` is no longer read by the lifecycle test. Remove it
from older run scripts; the test no longer installs a credential payload.

On Linux, also set `NGG_MICROVM_BENCH_SIDECAR_DIR` and
`NGG_MICROVM_BENCH_SIDECAR_SHA256` to the absolute bundle directory and its
manifest digest. Run from the repository root. The runner writes
`tools/benchmarks/microvm/records/<run>.json` only after all requested cycles finish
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
revision before comparing records in this tree.

The six 2026-10-21 orchestrator records predate these fields. Their
`historical_gaps` arrays identify host facts, spawn timings and start
classifications that were never captured. Available maximum timings were
derived from the recorded cycles. Artifact sizes were matched by digest
against staged files, and teardown percentiles were derived from the recorded
cycles. These legacy records are incomplete acceptance evidence.

## GPUI dashboard cold start (NGG-2276)

`tools/benchmarks/gpui_cold_start.sh <binary> <data-dir> <runs> <csv>` launches the
`gitvane-gpui` release binary with `GITVANE_DATA_DIR=<data-dir>`. For each run it waits
for `gitvane::startup` `first_dashboard_frame_with_rows` in `<data-dir>/gitvane.log`,
records `elapsed_ms` and the wall time from spawn, then kills the process.

The event fires once every local recent has left Loading. Its clock starts in `main()`,
so `elapsed_ms` excludes exec and dyld time, while `wall_ms` includes them plus up to
20 ms of polling. The fixture must hold `release`-profile recents: with none, the event
never fires.

Result, 2026-11-07:

- Binary: CI Dagger cross-build (NGG-2279) of `5e67e8efa`, aarch64-apple-darwin, release profile with `runtime-shaders`.
- Host: Apple M1 Max, 32 GiB.
- Fixture: a copy of a real state store holding 5 local `release` recents, the largest a 12,431-commit checkout of this repository.
- 12 process-cold runs; the OS page cache was not purged.

| Metric | Median | p95 | Min | Max |
|---|---|---|---|---|
| `elapsed_ms` | 348.5 | 357.7 | 339.0 | 357.7 |
| `wall_ms` | 400.5 | 417.0 | 384.0 | 417.0 |

The first launch after a new binary paid the `runtime-shaders` compile and measured 659.6 ms
(`elapsed_ms`); it is not in the table.
