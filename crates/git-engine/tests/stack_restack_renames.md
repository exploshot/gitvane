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


## Project-sized controlled histories

```sh
make measure-restack-representative REPRESENTATIVE_SNAPSHOT=/tmp/ngg-resume-0919/representative-22cdc596.tar
```

The orchestrator exported this archive from committed GitVane snapshot
`22cdc5965ee065ece90004cdbbe25c64b5db87f9`. It is an external measurement input,
never committed. Dagger verifies SHA-256
`7ff330bb7b35e8fea3fd79616dd7266d2b8824ea768a676e4ca4a239a51064bd`
before extraction. Each disposable repository independently imports and checks
Git tree `c6955576c1b1efd2ba0364be388dc7cf4dfc53f6`, preserving nested paths,
blob bytes, executable modes and symlink targets. Runtime guards require at
least 2,000 blobs and 20 MB; exact populations are printed. The original
repository and extracted source snapshot are never mutated by fixture code.

Three controlled histories use the actual README content on that full tree:
rename plus appended edit, competing renames, and the existing successful
synthetic-anchor topology extended by a README rename/edit and a conflicting
descendant. Each runs three fresh fixtures: nine preview/apply operations,
18 duration values, and 27 default/on/off primitive comparisons. Preview and
apply are timed separately; fixture import and validation are outside those
timers. Primitive comparison runs afterward and measures tree lookup plus merge
index creation. These are warm-after-preview/validation observations, not cold
filesystem measurements. Release compilation is outside every timer.

Every result checks exact expected trees or conflict paths, journal equality,
operation steps matching rewritten refs and node population. Competing renames
must pause without moving refs; anchor recovery must record SyntheticAnchor and
leave its conflicting descendant paused. The off control intentionally loses rename
semantics (rename/edit conflicts, competing renames become separate files).
Default/on comparisons do not change the production engine's options.

Record all nine NGG406_REP_RUN and 27 NGG406_REP_PRIMITIVE rows, deduplicating
only byte-identical repeated tool output. NGG406_PROJECT rows identify imported
population/tree; the target also prints engine platform and Rust version.
Summarize median/range per history and phase, and per primitive mode. Keep the
source SHA, pinned snapshot provenance and checksum in the ticket evidence.

This closes the project-size and real preview/apply evidence gaps if assertions
pass. Histories are constructed on real project content, not a replay of the
project's original development history. They represent bounded text-file
rename scenarios and the documented anchor shape; they do not establish
performance for arbitrary binary files, massive rename sets or all histories.
No production behavior change or ticket closure is automatic.
