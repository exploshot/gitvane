# NGG-406 measurement recipe

The checked-in libgit2 already enables rename detection for `merge_trees(...,
None)`. `vendor/git2/src/repo.rs` passes a null options pointer;
`vendor/libgit2-sys/libgit2/src/libgit2/merge.c` normalizes null options using
`GIT_MERGE_OPTIONS_INIT`; that initializer in `include/git2/merge.h` sets
`GIT_MERGE_FIND_RENAMES`. Explicit `find_renames(true)` is therefore a control,
not a proposed behavior change. Rename detection does not imply copy tracking.

No production options change is proposed. Keep NGG-406 open until results have
been recorded and reviewed.

## Remote execution only

The orchestrator runs this from the assigned checkout with its Dagger engine
configuration. It acquires the existing gate lock and releases it on success or
failure. A fresh required run ID prevents reuse of cached measurement output.
Compilation and execution stay inside the pinned Dagger Rust container with
one Cargo build job; the test runner also uses one thread.

```sh
make measure-restack-renames
```

The focused Dagger function first runs the correctness binary in release mode,
then selects only `measure_rename_detection_cost` with `--exact --ignored
--nocapture`. Both invocations use the existing Cargo snapshot wrapper and
runtime test-population guard. Run the Make target again for a fresh process.
No host Cargo invocation is part of this recipe.

The correctness invocation runs five fixtures: rename plus edit, competing
renames, unrelated edit, copy isolation, and a bounded committed history with
similarity-based renames. Default and explicit-on must give identical expected
clean trees or conflict records. Explicit-off is a negative control: rename/edit
conflicts must remain observable. These directly test the merge primitive used
by replay and synthetic-anchor transport; they do not establish end-to-end
restack acceptance or the ancestry-walk limit.

The ignored probe generates two deterministic synthetic workloads: 16 and 128
renamed files, 40 lines per file, each with an independent edit on each side,
and 16 preceding commits. Five samples per mode yield 30 measurement rows.
Mode order rotates per sample; first samples can include cold object-cache
cost. No setup/commit creation or output-tree writing is inside the timer.
The timer covers tree lookup and merge-index creation, including similarity
matching. Every sample also validates its resulting tree or expected conflict.

Record source SHA, engine platform, Rust/libgit2 versions, release profile,
all 30 raw rows, and median/range per width/mode in NGG-406. Report default/on
ratios and off-mode time separately: off changes correctness, so it is not an
equivalent speedup. Re-run the probe in a fresh process to assess cache effects.
These bounded synthetic histories cover the requested correctness shapes and
provide a reproducible cost baseline. They do not alone establish representative
project cost: they use flat UTF-8 files and do not model large/binary files or
real rename churn. A follow-up can use this repository’s authorized history; no
private user repository is inherently required. Select and record representative
commit ranges before tuning thresholds or adopting another rename/copy strategy. No timing threshold is
asserted in CI. The ordinary full gate runs correctness fixtures, not the probe.
