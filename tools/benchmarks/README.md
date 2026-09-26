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
