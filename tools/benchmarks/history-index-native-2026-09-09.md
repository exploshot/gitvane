# Indexed history native baseline

Measured on `6c224d6982b2c3b9bf7ec46485006f07f298f7d7`, which passed the full
Dagger gate and was pushed to `codex/dashboard-workspace`. This is a development
Tauri/WebKit observation, not release-build or cold-storage acceptance.

## Environment

- Mac13,1, 32 GiB RAM, macOS 26.4 (25E246).
- Existing native app, focused and visible, 1280 × 800 at DPR 1.
- Nixpkgs at `/Volumes/data/Development/nixpkgs`; existing complete index
  contained 1,186,094 commits across its selected refs. One worktree row makes
  the scroll extent 1,186,095 rows. This is not a single-branch GitHub count.
- Retained selection/diff panels left a 633 × 231 graph viewport.
- Builds were stopped during measurements. The durable index and OS cache were
  warm; no user data or cache was deleted to simulate a cold start.

## Results

Twelve alternating jumps to zero-based commit ordinals 50,000 and 500,000 all
hydrated the exact requested SHA. Every target was absent from the frontend Map
before its request. The Map stayed within 5,000 entries and the measured graph
mounted 27 rows. The target SHAs were respectively
`22ec673864ab83ff83117eb15319e5a24767388a` and
`3671a682e950de9ed475d17c435ad164342c8c9d`.

| Ordinal | Six hydration samples, milliseconds |
| --- | --- |
| 50,000 | 25, 31, 16, 17, 16, 16 |
| 500,000 | 50, 17, 16, 16, 17, 16 |

Skeletons were observed at 8, 18 and 14 ms in three samples. Other requests
hydrated before a sampled frame showed a skeleton; those samples do not prove
whether a placeholder appeared between frames. One hydration sample reached
50 ms, so these results do not establish a strict under-50-ms guarantee.

Closing and reopening the repository tab produced first-visible-commit samples
of **901 ms** and **878 ms**. The latter traced command names and durations only,
without recording arguments or returned data. Its largest animation-frame gap
was 268 ms. Both samples miss the under-100-ms opening target, even with a warm
index. Several commands resolved together at 807 ms; their frontend durations
cannot distinguish backend queue time from delayed WebView callbacks.

## Method and limits

A scratch instrument observed current Vue state and DOM identity, checked each
ordinal against its cached SHA, and timed scroll events to matching DOM rows at
animation-frame observation. It validated snapshot, repository, filter, focus,
viewport and cache bounds. Scroll position was restored after deep samples.
An earlier instrument used stale DOM selectors and failed during initial layout;
those samples were preserved as invalid and excluded.

The first-visible timer started immediately before the actual recent-repository
button click in the same WebView invocation. Reopening a tab is not first-ever
repository startup. Read-only instrumentation adds overhead; animation-frame
observations are not compositor timestamps or sustained 60-FPS proof. Backend
populated-range latency and zero-copy deserialization require separate evidence.

Raw JSON and a screenshot are retained in the local audit directory under
`/Volumes/data/claude-scratch/codex-phase2-audit/`, with the prefix
`history-native-6c224d6-`.

## Bounded provisional-layout experiment

With the reviewed known-total and provisional viewport changes applied but not
yet committed, two later observations showed provisional first rows at 746 ms
and 682 ms. The former followed an automatic development-app reload; the latter
was a warm tab reopen. Largest observed frame gaps were 95 ms and 87 ms. Initial
viewport bounds had not yet settled at first observation. These are limited
before/after observations, not a controlled release benchmark.

The traced reopen still had its first indexed range pending from approximately
79 to 736 ms, while branch enumeration and watcher setup were active. This
justifies investigating scheduling separately; it does not identify the entire
interval as backend queue time. Neither observation meets the startup target.

## Reserved indexed-read lane experiment

After adding a bounded lane for range/progress reads and their grant admission,
a quiet native observation showed the first indexed commit at 178 ms. The app
had automatically reloaded; its durable index remained warm. Repository open
started from the recent-repository button with no existing matching graph.
There were no instrumentation or viewport validation failures. This single
sample improves on the previous observations but still misses 100 ms.

Subsequent uncached frontend jumps to ordinal 500,000 and 50,000 hydrated the
same exact target SHAs in 43 ms and 27 ms, with skeletons observed at 9 ms and
7 ms. Both settled views mounted 27 rows; the Map stayed within its cap.
The bounded frame buffer eventually retained idle frames rather than the opening
interval, so its final frame distribution cannot establish startup or 60-FPS
acceptance. Raw observations are in `history-native-lane.json` in the audit
directory. These measurements used the uncommitted history changes on 6c224d6.

## Optimized store range benchmark

`make bench-history-index-range` completed in the Linux aarch64 Dagger container
with 600,000 deterministic records, 624–710 JSON bytes each, in a 1,078,472,704-byte
database. The optimized benchmark validated populated exact ordinals and payloads
outside the timed public store call. It sampled 40 reads per case after two
warmups, at offsets 0, 50,000 and 500,000, with 60, 500, 1,024 and 5,000 records.

All 360 samples of up to 1,024 records were below 2 ms; the largest was 1.503 ms.
All 120 samples of 5,000 records exceeded 2 ms, with per-offset p95 values of
6.217, 6.084 and 6.296 ms. The largest was 6.495 ms. The broad under-2-ms target
therefore does not hold for the maximum range. This is warm, synthetic store
evidence without a concurrent writer; it excludes IPC encoding and rendering
and does not establish zero-copy deserialization. Raw samples and provenance are
in [history-index-range-2026-09-09.json](history-index-range-2026-09-09.json).

## Reused status-admission experiment

A subsequent quiet-engine observation after reusing the original status
admission showed the first indexed commit at 211 ms, with a maximum sampled
frame interval of 108 ms. The app had reloaded, the durable index was warm,
and the same focused viewport and actual recent-repository click were used.
There were no instrumentation or viewport validation failures. Background
read-only code review was active, so this is not a controlled comparison with
178 ms and does not establish either a speedup or regression. It still misses
100 ms. Raw data is retained as `history-native-status-admission.json` in the
audit directory; this sample used uncommitted changes on f612910.

## Warm command-timing diagnostic

A quiet native reopen on 785970d plus the uncommitted owned-serving and remote
connection contract changes showed the first indexed commit at 90 ms. The
1,186,094-record durable index was complete; there was no existing matching
graph at the click. The focused webview remained visible, with no instrumentation
or viewport validation errors. Independent read-only reviews were active; no
Make/Dagger pipeline ran during this observation.

The first index-status command started at 8 ms and settled at 72 ms; the first
range started at 74 ms and settled at 79 ms. The observed 2 ms status-to-range
gap does not justify attributing this sample's startup delay to frame scheduling.
Later branch and provisional-graph responses settled at 559 ms and 571 ms,
followed by another index-status/range sequence. Command timings include IPC,
queueing and JavaScript delivery; they are not Rust execution timings.

The instrument observed 31 calls through the single loaded bindings generation,
dropped no records and restored all 88 wrapped command descriptors. Its namespaces
were removed afterward. The 328 frame intervals included an 84 ms maximum and
200 intervals above 16.67 ms. This one sub-100-ms startup does not supersede the
earlier 178/211-ms samples or establish consistent startup or 60-FPS acceptance.
Raw evidence is `history-startup-command-timing-result.json` in the audit directory.
